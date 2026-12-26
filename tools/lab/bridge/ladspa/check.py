# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private compressor bundle and test the LADSPA child and LV2 adapter."""
import argparse
import hashlib
import os
from pathlib import Path
import shlex
import shutil
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
ROOT = LAB.parents[2]


def environment(tmp):
    return dict(PATH="/usr/bin:/bin", HOME=tmp, TMPDIR=tmp, LC_ALL="C", XDG_CONFIG_HOME=tmp,
                XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp, LADSPA_PATH=tmp, LV2_PATH=tmp,
                ASAN_OPTIONS="detect_leaks=0")


def compile_to(tmp, name, *sources, sanitize=False):
    flags = ["c++", "-std=c++17", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
             "-ffp-contract=off", "-pthread", "-O2", "-I", tmp, "-I", ROOT / "libs/ardour"]
    if sanitize:
        flags.extend(["-O1", "-g", "-fsanitize=address,undefined", "-fno-omit-frame-pointer",
                      "-fno-sanitize-recover=all", "-DBRIDGE_SANITIZE"])
    if name.suffix == ".so":
        flags.extend(["-shared", "-fPIC", "-Wl,-z,defs"])
    subprocess.run([*flags, *sources, "-o", name], check=True, env=environment(tmp), cwd=HERE)


def pkg(tmp, *packages):
    opts = subprocess.check_output(["pkg-config", "--cflags", "--libs", *packages],
                                   text=True, env=environment(tmp))
    return ["-isystem" + v[2:] if v.startswith("-I") else v for v in shlex.split(opts)]


def worker(tmp, bundle, sanitize, inject=False):
    # Compile a real shared object. Bind exactly this image to the worker before
    # startup. Never accept a plugin file from the command line or session.
    image = tmp / "compressor.so"
    compile_to(tmp, image, "compressor.cc", *(["-DD6_INJECT"] if inject else []), sanitize=sanitize)
    raw = image.read_bytes()
    print("LADSPA", "fault" if inject else "normal", hashlib.sha256(raw).hexdigest(), flush=True)
    with (tmp / "effect_image.h").open("w") as out:
        out.write("static unsigned char effect_image[] = {\n")
        for i in range(0, len(raw), 32):
            out.write(",".join(map(str, raw[i:i + 32])) + ",\n")
        out.write("};\n")
    compile_to(tmp, bundle / "bridge-host", "host.cc", "-ldl", sanitize=sanitize)


def build(tmp, bundle, sanitize=False):
    bundle.mkdir()
    worker(tmp, bundle, sanitize)
    compile_to(tmp, bundle / "adapter.so", "-fvisibility=hidden", "adapter.cc", LAB / "process.cc",
               "-ldl", *pkg(tmp, "lv2"), sanitize=sanitize)
    for name in ("manifest.ttl", "voice.ttl"):
        shutil.copyfile(HERE / name, bundle / name)


def protocol(tmp, bundle):
    # Independent sender, including bad route metadata and malformed state.
    def header(tag, number):
        return struct.pack("<IIQ", tag, 48000, number)

    hello = header(0x02425103, 0) + bytes(2048)
    ack = header(0x02524103, 0) + bytes(1024)

    def verify(data, expected, code):
        result = subprocess.run([bundle / "bridge-host", str(os.getpid())], input=data, capture_output=True,
                                timeout=3, env=environment(tmp), cwd=tmp)
        if result.returncode != code or result.stdout != expected:
            raise RuntimeError(f"wire status {result.returncode} expected {code}: {result.stderr!r}")

    def vector(v, end):
        return struct.pack("<256f", *([v] * 255), end)

    def packet(seed=0., uid=0xfad046, release=50., tag=-60401.):
        return (header(0x02425103, 1) + vector(-.75, tag) + vector(.125, seed)
                + vector(2.5, uid) + vector(release, tag))

    # .75 peak -> .125 + (.75 - .125) / 2.5 = .375, signed output.
    wet = header(0x02524103, 1) + vector(-.375, .75)
    verify(hello + packet(), ack + wet, 0)
    verify(hello + packet() * 2, ack + wet, 5)
    verify(header(0x02425102, 0) + bytes(2048), b"", 3)
    for bad in (packet(uid=0xfad006), packet(tag=0), packet(seed=-1), packet(seed=float("nan")),
                packet(release=0), packet(release=float("inf"))):
        verify(hello + bad, ack, 5)
    print("PASS LADSPA wire, identity, port ranges, seed and sequence", flush=True)


def check(tmp, sanitize, build_only):
    bundle = build_only.resolve() if build_only else tmp / "voice.lv2"
    build(tmp, bundle, sanitize)
    if build_only:
        print(bundle)
        return
    protocol(tmp, bundle)
    driver = tmp / "test"
    compile_to(tmp, driver, "test.cc", *pkg(tmp, "lilv-0", "lv2"), sanitize=sanitize)
    subprocess.run([driver, bundle, "signal"], check=True, cwd=tmp, env=environment(tmp), timeout=15)
    fault = tmp / "fault.lv2"
    shutil.copytree(bundle, fault)
    worker(tmp, fault, sanitize, inject=True)
    subprocess.run([driver, fault, "fault"], check=True, cwd=tmp, env=environment(tmp), timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-only", type=Path, help="new directory for the normal LV2 bundle")
    parser.add_argument("--sanitize", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="d6-voice-") as work:
        check(Path(work), args.sanitize, args.build_only)
