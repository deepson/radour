# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the original live Dummy save probe, requiring agreement at BOTH ports."""
import argparse
import ast
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path, help="configured source tree matching the Waf install")
parser.add_argument("--library-dir", type=Path, help="private directory containing libardour.so.3")
parser.add_argument("--pairs", type=int, default=512)
args = parser.parse_args()
if not 1 <= args.pairs <= 4096:
    parser.error("use 1..4096 auxiliary pairs")
tree = args.tree.resolve(strict=True)
config = (tree / "build/c4che/_cache.py").read_text().splitlines()
lib = Path(next(ast.literal_eval(s.split(" = ", 1)[1]) for s in config if s.startswith("LIBDIR = "))) / "ardour9"
target = args.library_dir.resolve(strict=True) if args.library_dir else lib
library = target / "libardour.so.3"
digest = hashlib.sha256(library.read_bytes()).hexdigest()


def overlay(tmp):
    # The unmodified probe reads LIBDIR from its Waf cache. Give it a private
    # view of the install with only the soname and linker alias redirected.
    for path in ("libs", "session_utils", "build/libs", "build/session_utils"):
        (tmp / path).parent.mkdir(exist_ok=True)
        (tmp / path).symlink_to(tree / path)
    (tmp / "build/c4che").mkdir()
    (tmp / "build/c4che/_cache.py").write_text("\n".join(
        f"LIBDIR = {str(tmp)!r}" if line.startswith("LIBDIR = ") else line for line in config))
    dll = tmp / "ardour9"
    dll.mkdir()
    for path in lib.iterdir():
        if not path.name.startswith("libardour.so"):
            (dll / path.name).symlink_to(path)
    for name in ("libardour.so", "libardour.so.3"):
        (dll / name).symlink_to(library)


def verify_save(tmp, method):
    cmd = [sys.executable, "-B", here.parent / "test_latency_routes_save.py", tmp, "--pairs", str(args.pairs)]
    if method == "auto":
        cmd.append("--via-auto-connect")
    result = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=220)
    print(result.stdout, flush=True, end="")
    if result.returncode:
        raise SystemExit(result.returncode)
    if f"'libardour.so.3': '{digest}'" not in result.stdout or "PASS 8 snapshots" not in result.stdout:
        raise RuntimeError("Unexpected library fingerprint or missing result")
    for mode, phase in [("Single", 0), ("Quick", 0), ("Overlap", 1), ("Published", 2)]:
        for suffix, bit in (("On", 1), ("Off", 0)):
            name = mode + suffix
            save = rf"^SAVE {name} live={bit} cached={bit}{bit} auto_idle=1 events={phase}-{phase} pad=\d+ rc=0$"
            opened = rf"^{name} +expected={bit} xml={bit}{bit} reopened={bit} OK$"
            for pattern in (save, opened):
                if len(re.findall(pattern, result.stdout, re.M)) != 1:
                    raise RuntimeError(f"Both ports must agree: {pattern}")


def lifecycle(tmp):
    job = tmp / "lifecycle"
    job.mkdir()
    flags = {}
    for line in config:
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES", "PREFIX"} or key.startswith("INCLUDES_"):
            flags[key] = ast.literal_eval(value)
    prefix = Path(flags["PREFIX"])
    includes = ["session_utils", "libs", "build/libs", "build/libs/ardour", "build/libs/pbd"]
    includes.extend(str(d) for d in (tree / "libs").iterdir() if d.is_dir())
    for key, paths in flags.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    common = sorted((tree / "build/session_utils").glob("common.cc.*.o"))[0]
    cxx = flags["CXX"] + flags["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
    cxx += ["-D" + d for d in flags["DEFINES"]] + ["-I" + str(tree / p) for p in dict.fromkeys(includes)]
    cxx += [here / "lifecycle.cc", common, "-L" + str(tmp / "ardour9"), "-Wl,-rpath-link," + str(lib),
            "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    cxx += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                   text=True).split()
    exe = job / "probe"
    subprocess.run(cxx + ["-o", exe], cwd=job, check=True)
    (job / "dll/backends").mkdir(parents=True)
    dummy = "backends/libdummy_audiobackend.so"
    (job / "dll" / dummy).symlink_to(lib / dummy)
    (job / "dll/panners").symlink_to(lib / "panners")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": f"{target}:{lib}",
           "ARDOUR_DLL_PATH": str(job / "dll"), "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (job / key).mkdir(mode=0o700)
        env[key] = str(job / key)
    loaded = subprocess.check_output([exe], cwd=job, env=dict(env, LD_TRACE_LOADED_OBJECTS="1"), text=True)
    if f"libardour.so.3 => {library} (" not in loaded:
        raise RuntimeError("Unexpected libardour in lifecycle probe")
    result = subprocess.run([exe, str(args.pairs)], env=env, cwd=job, timeout=30, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout, end="", flush=True)
    if (result.returncode or "[ERROR]" in result.stdout or "[FATAL]" in result.stdout
            or "PASS pending close and reverse edits" not in result.stdout):
        raise SystemExit(2)
    a, b = "Probe/audio_out 1", "Master/audio_in 1"
    for name in ("ReverseOn", "ReverseOff", "Closing"):
        xml = ET.parse(job / "ProbeTest" / (name + ".ardour"))
        for port, peer in [(a, b), (b, a), ("Master/audio_in 2", None)]:
            ports = xml.findall(f"./Routes/Route/IO/Port[@name='{port}']")
            expected = [peer] if peer and name != "ReverseOff" else []
            if len(ports) != 1 or [c.get("other") for c in ports[0].findall("Connection")] != expected:
                raise RuntimeError(f"Incorrect XML in {name} at {port}")
    print("PASS reverse and close XML", flush=True)


with tempfile.TemporaryDirectory(prefix="port-save-check-") as directory:
    tmp = Path(directory)
    overlay(tmp)
    lifecycle(tmp)
    for method in ("direct", "auto"):
        verify_save(tmp, method)
subprocess.run([sys.executable, "-B", here.parent / "test_routing_ref_ports.py", tree,
                "--library-dir", target, "--repeats", "1"], check=True)
if digest != hashlib.sha256(library.read_bytes()).hexdigest():
    raise RuntimeError("Library changed during test")
print("PASS 19 snapshots at both endpoints, pending close and connection callbacks")
