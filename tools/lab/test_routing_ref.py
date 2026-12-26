# SPDX-License-Identifier: GPL-3.0-or-later
"""Read an existing Waf tree and its installation. Build only the test and its LV2 probe."""
import ast
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
if len(sys.argv) != 2:
    raise SystemExit("usage: test_routing_ref.py PATH_TO_CONFIGURED_TREE")
tree = Path(sys.argv[1]).resolve(strict=True)
build = tree / "build"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CC", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
prefix = Path(cache["PREFIX"])
lib = Path(cache["LIBDIR"]) / "ardour9"


# Waf assigns a numeric suffix per utility built from the same common.cc.
objects = sorted((build / "session_utils").glob("common.cc.*.o"))
if not objects:
    raise SystemExit("Missing session_utils/common.cc.*.o in the supplied build")
reference = [objects[0], lib / "libardour.so.3", lib / "LV2/a-comp.lv2/a-comp.so",
             lib / "backends/libdummy_audiobackend.so"]


def fingerprint():
    return {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in reference}


before = fingerprint()
includes = ["session_utils", "libs", "build/libs", "build/libs/ardour", "build/libs/pbd"]
includes.extend(str(d) for d in (tree / "libs").iterdir() if d.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
flags += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
flags += [here / "test_routing_ref.cc", objects[0],
          "-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
flags += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"], text=True).split()

with tempfile.TemporaryDirectory(prefix="native-routing-") as work:
    tmp = Path(work)
    exe = tmp / "routing"
    dll = tmp / "dll"
    (dll / "backends").mkdir(parents=True)
    (dll / "backends/libdummy_audiobackend.so").symlink_to(lib / "backends/libdummy_audiobackend.so")
    (dll / "panners").symlink_to(lib / "panners")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": str(lib),
           "ARDOUR_DLL_PATH": str(dll),
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9"),
           "ARDOUR_NO_PATCHFILES": "1"}
    for key in ("LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (tmp / key).mkdir(mode=0o700)
        env[key] = str(tmp / key)
    (tmp / "LV2_PATH/a-comp.lv2").symlink_to(lib / "LV2/a-comp.lv2")
    bundle = tmp / "LV2_PATH/delay.lv2"
    bundle.mkdir()
    (bundle / "manifest.ttl").write_text("""@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
<urn:dawlab:routing-delay> a lv2:Plugin ;
    doap:name "DAW Lab routing test" ;
    lv2:binary <delay.so> ;
    lv2:port
        [ a lv2:InputPort, lv2:AudioPort ; lv2:index 0 ; lv2:symbol "in" ; lv2:name "Input" ],
        [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ; lv2:name "Output" ],
        [ a lv2:OutputPort, lv2:ControlPort ; lv2:index 2 ; lv2:symbol "latency" ; lv2:name "Latency" ;
          lv2:designation lv2:latency ; lv2:portProperty lv2:reportsLatency, lv2:integer ;
          lv2:minimum 0 ; lv2:maximum 37 ] .
""")
    subprocess.run(cache["CC"] + ["-shared", "-fPIC", here / "test_routing_ref_delay.c",
                                 "-o", bundle / "delay.so"], cwd=tmp, check=True)
    subprocess.run(flags + ["-o", exe], cwd=tree, check=True)
    # Each render starts with 16384/64 silent blocks, followed by 8381 frames.
    # Split mode has 24 complete 349-frame sequences plus 1 and 4 frames.
    blocks = {64: 256 + 131, 127: 256 + 66, 0: 256 + 24 * 7 + 2}
    notices = set()
    for keys in (0, 1, 2):
        baseline = None
        for period in (64, 127, 0):
            job = tmp / f"case-{keys}-{period}"
            job.mkdir()
            for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                        "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR"):
                (job / key).mkdir(mode=0o700)
                env[key] = str(job / key)
            pcm = job / "native.pcm"
            native = subprocess.run([exe, pcm, str(keys), str(period)], cwd=job, env=env,
                                    timeout=30, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if native.returncode or "[ERROR]" in native.stdout or "[FATAL]" in native.stdout:
                raise RuntimeError(f"{job.name} exit={native.returncode}\n{native.stdout}")
            if native.stdout.splitlines().count(f"Dummy freewheel blocks={blocks[period]}") != 1:
                raise RuntimeError(f"{job.name} incomplete freewheel render\n{native.stdout}")
            for line in native.stdout.splitlines():
                if line.strip() and line not in notices:
                    print(line, file=sys.stderr)
                    notices.add(line)
            data = pcm.read_bytes()
            if len(data) != 8381 * 4 * 4:
                raise RuntimeError(f"Truncated PCM: {len(data)} bytes")
            if baseline is None:
                baseline = data
            elif baseline != data:
                at = next(i for i, (a, b) in enumerate(zip(baseline, data)) if a != b) // 4
                old, new = (buf[4 * at:4 * at + 4] for buf in (baseline, data))
                raise RuntimeError(f"Segment mismatch: keys={keys} period={period} channel={at // 8381} "
                                   f"sample={at % 8381} baseline={old.hex()} actual={new.hex()}")
            # Regression: in split mode, a missed callback could clear the first
            # sample of stem 0 at frame 222, heard on channel 1 after the 37-frame delay.
            offset = 4 * (8381 + 259)
            if keys == 0 and data[offset:offset + 4] != struct.pack("=f", 0.0625):
                raise RuntimeError(f"{job.name} channel=1 sample=259 expected 0.0625")
        (tmp / f"{keys}.pcm").write_bytes(baseline)
        print(f"Native {keys} active keys, 3 schedules, sha256={hashlib.sha256(baseline).hexdigest()}", flush=True)
    if before != fingerprint():
        raise RuntimeError("The reference changed during the test")
    for name, digest in before.items():
        print(f"{name} sha256={digest}", flush=True)

    # Never use the workspace's default or the integrator's shared target.
    cargo = dict(os.environ, ROUTING_REF=work, CARGO_NET_OFFLINE="true",
                 CARGO_TARGET_DIR=os.environ.get("ROUTING_TARGET_DIR", str(tmp / "target")))
    result = subprocess.run(["cargo", "test", "--offline", "--locked", "-j1", "-p", "daw-lab-audio",
                             "--test", "routing", "--", "--include-ignored", "--nocapture",
                             "--test-threads=1", "insert_reference::"],
                            cwd=here.parents[1] / "rust-daw", env=cargo, text=True, stdout=subprocess.PIPE)
    print(result.stdout, end="")
    result.check_returncode()
    if result.stdout.count("exact_samples=100572") != 3 or "2 passed" not in result.stdout:
        raise RuntimeError("Missing Rust comparison")
