# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private LV2 bundle and run just the D6 acceptance tests on Linux."""
import argparse
import os
from pathlib import Path
import shlex
import shutil
import struct
import subprocess
import tempfile

source = Path(__file__).resolve().parent
root = source.parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--groups", action="store_true", help="also expose 2/4/8-node LV2 chains")
parser.add_argument("--build-only", type=Path, metavar="NEW_BUNDLE.lv2")
checks = parser.add_mutually_exclusive_group()
checks.add_argument("--sanitize", action="store_true", help="enable AddressSanitizer and UBSan")
checks.add_argument("--tsan", action="store_true", help="check the LV2 client and queue with ThreadSanitizer")
args = parser.parse_args()


def protocol(bundle, env):
    # Independent wire-format client, including sequence numbers above 2^32.
    def packet(seq, gain=0.25, tag=0x01425144):
        return struct.pack("<IIQ512f", tag, 44100, seq, *([0.5] * 256), *([gain] * 256))

    def reply(seq, value):
        return struct.pack("<IIQ256f", 0x01524144, 44100, seq, *([value] * 256))

    def verify(data, expected, code):
        result = subprocess.run([bundle / "bridge-host", str(os.getpid())],
                                input=data, capture_output=True, env=env, cwd=bundle, timeout=3)
        if result.returncode != code or result.stdout != expected:
            raise RuntimeError(f"protocol check failed, rc={result.returncode}: {result.stderr!r}")

    seq = 2**32 + 3
    verify(packet(0) + packet(seq), reply(0, 0) + reply(seq, 0.125), 0)
    verify(packet(0, tag=0x02425144), b"", 3)
    verify(packet(0) + packet(seq) * 2, reply(0, 0) + reply(seq, 0.125), 5)
    verify(packet(0) + packet(1, float("nan")), reply(0, 0), 5)
    verify(packet(0, tag=0x02425109), b"", 3)
    tag = 0x02425102
    ack = struct.pack("<IIQ256f", 0x02524102, 44100, 0, *([0.] * 256))
    wet = struct.pack("<IIQ256f", 0x02524102, 44100, seq, *([0.0625] * 256))
    second = struct.pack("<256f", *([.5] * 256))
    verify(packet(0, tag=tag) + packet(seq, tag=tag) + second, ack + wet, 0)
    verify(packet(0, tag=tag) + packet(seq) + second, ack, 5)
    print("wire: 44.1 kHz PCM, version, replay, group size and invalid gain OK", flush=True)


def group_metadata(bundle):
    """Preserve the single-node URI and control layout in every variant."""
    manifest = bundle / "manifest.ttl"
    original = manifest.read_text()
    subject = "<urn:dawlab:bridge-gain>"
    text = (bundle / "bridge.ttl").read_text()
    if not text.rstrip().endswith("] ."):
        raise ValueError("Unexpected bridge.ttl terminator")
    with manifest.open("a") as out:
        for nodes in (2, 4, 8):
            uri = f"<urn:dawlab:bridge-gain-{nodes}>"
            name = f"bridge-{nodes}.ttl"
            out.write("\n" + uri + original.split(subject)[1].replace("<bridge.ttl>", f"<{name}>"))
            group = text.rstrip()[:-1].replace(subject, uri).replace("Gain (", f"Gain ×{nodes} (")
            for n in range(2, nodes + 1):
                group += f""", [
        a lv2:InputPort, lv2:ControlPort ;
        lv2:index {n + 6} ; lv2:symbol "gain_{n}" ; lv2:name "Gain {n}" ;
        lv2:default 1.0 ; lv2:minimum 0.0 ; lv2:maximum 4.0
    ]"""
            (bundle / name).write_text(group + " .\n")


def build(tmp):
    env = dict(PATH=os.environ["PATH"], LC_ALL="C", HOME=tmp, TMPDIR=tmp,
               XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp, LV2_PATH=tmp)
    bundle = args.build_only.resolve() if args.build_only else tmp / "dawlab-bridge.lv2"
    bundle.mkdir()
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra",
             "-Wpedantic", "-O2", "-I", root / "libs/ardour", "-pthread"]
    if args.sanitize:
        env["ASAN_OPTIONS"] = "detect_leaks=0"
        flags += ["-O1", "-g", "-fsanitize=address,undefined", "-fno-omit-frame-pointer",
                  "-fno-sanitize-recover=all", "-DBRIDGE_SANITIZE"]

    if args.tsan:
        env["TSAN_OPTIONS"] = "halt_on_error=1"

    def compile_to(target, *sources):
        mode = ["-fPIC", "-shared", "-Wl,-z,defs"] if target.suffix == ".so" else []
        if args.tsan and target.name in {"bridge.so", "test"}:
            mode += ["-O1", "-g", "-fsanitize=thread"]
        subprocess.run([*flags, *mode, *sources, "-o", target], env=env, cwd=source, check=True)

    def pkg(*names):
        options = shlex.split(subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", *names], env=env, text=True))
        return ["-isystem" + s[2:] if s.startswith("-I") else s for s in options]

    compile_to(bundle / "gain.so", "gain.cc")
    compile_to(bundle / "bridge-host", "host.cc", "-ldl")
    if args.groups:
        flags.append("-DBRIDGE_GROUPS")
    compile_to(bundle / "bridge.so", "-fvisibility=hidden", "bridge.cc", "process.cc", *pkg("lv2"))
    for name in ("manifest.ttl", "bridge.ttl"):
        shutil.copyfile(source / name, bundle / name)
    if args.groups:
        group_metadata(bundle)
    if args.build_only:
        print(bundle)
        return
    protocol(bundle, env)
    compile_to(tmp / "fault.so", "-DBRIDGE_TEST_ABORT", "gain.cc")
    compile_to(tmp / "test", "test.cc", *pkg("lilv-0"))
    subprocess.run([tmp / "test", bundle], env=env, cwd=tmp, check=True, timeout=20)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="lab-bridge-") as work:
        build(Path(work))
