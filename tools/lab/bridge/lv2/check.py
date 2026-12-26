# SPDX-License-Identifier: GPL-3.0-or-later
"""Private direct/isolated comparison of the Studio ACE Compressor stereo LV2."""
import argparse
import hashlib
import math
import os
from pathlib import Path
import shlex
import shutil
import stat
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
LATENCY = 480
PINS = {
    "a-comp.so": "cb452e5d3bbbe22de1088dc2467fab1fa1c97335fedc415298709c28c0e895a6",
    "manifest.ttl": "142284e9513ddedea93b2bd599f8465be39170c10bce72ba42db39c5789a1f97",
    "a-comp.ttl": "101de4bcde8542ac8ffa61521740c7f710fbe4ae05a8b92631c5652fbeb8d567",
    "a-comp#stereo.ttl": "567553a67433cc53c03171e56c1663ab4a6484f17cbeab449d2f4538d1ba6ca0",
    "presets.ttl": "2c84f8ce378e510ce9c45d446c775b12c4bf5e03caf036e353ee955c198bb773",
}


def pinned(root):
    # Read a bounded set of regular files once. Consumers use only the bytes
    # already checked, not another lookup of the installed path.
    directory = root / "a-comp.lv2"
    if not directory.is_absolute() or directory.resolve() != directory:
        raise ValueError("Expected an absolute non-symlink path to the Studio LV2 directory")
    result = {}
    for name, digest in PINS.items():
        path = directory / name
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
            if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
                raise ValueError(f"{name} is not a regular file")
            data = f.read(65537)
        if len(data) > 65536 or hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"Unapproved ACE image or metadata: {name}")
        result[name] = data
    return result


def build(work, files, env, sanitize, fixtures=None):
    reference = work / "a-comp.lv2"
    reference.mkdir()
    for name, data in files.items():
        (reference / name).write_bytes(data)
    # Negative test: an altered private copy must fail before loading.
    binary = reference / "a-comp.so"
    binary.write_bytes(files["a-comp.so"] + b"\0")
    try:
        pinned(work)
    except ValueError as exc:
        if "Unapproved" not in str(exc):
            raise
    else:
        raise RuntimeError("Unpinned ACE accepted")
    binary.write_bytes(files["a-comp.so"])
    if pinned(work) != files:
        raise RuntimeError("ACE staging mismatch")
    print("PASS pinned ACE and rejected altered copy", PINS["a-comp.so"], flush=True)

    isolated = work / "isolated.lv2"
    isolated.mkdir()
    shutil.copyfile(HERE / "manifest.ttl", isolated / "manifest.ttl")
    original = files["a-comp#stereo.ttl"].decode()
    ports = original[original.index("lv2:port ["):original.index("rdfs:comment")].rstrip()
    template = (HERE / "ports.ttl.in").read_text()
    (isolated / "adapter.ttl").write_text(template.replace("@ACE_PORTS@", ports))
    raw = files["a-comp.so"]
    with (work / "ace_image.h").open("x") as out:
        out.write("static unsigned char ace_image[] = {\n")
        for i in range(0, len(raw), 32):
            out.write(",".join(map(str, raw[i:i + 32])) + ",\n")
        out.write("};\n")

    def pkg(*names):
        text = subprocess.check_output(["pkg-config", "--cflags", "--libs", *names], text=True, env=env)
        return ["-isystem" + v[2:] if v.startswith("-I") else v for v in shlex.split(text)]

    def compile_to(target, *sources):
        flags = ["c++", "-std=c++17", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                 "-ffp-contract=off", "-pthread", "-O2", "-I", work]
        if sanitize:
            flags += ["-O1", "-g", "-fsanitize=address,undefined", "-fno-omit-frame-pointer",
                      "-fno-sanitize-recover=all", "-DBRIDGE_SANITIZE"]
        subprocess.run([*flags, *sources, "-o", target], env=env, cwd=HERE, check=True)

    compile_to(isolated / "bridge-host", "host.cc", "-ldl", *pkg("lv2"))
    compile_to(isolated / "adapter.so", "-shared", "-fPIC", "-Wl,-z,defs", "-fvisibility=hidden",
               "adapter.cc", "../process.cc", "-ldl", *pkg("lv2"))
    compile_to(work / "driver", "test.cc", *pkg("lilv-0", "lv2"))
    if fixtures:
        # Only the synthetic fault suite gets these private peers. The
        # installed host contains neither the fault code nor an enable switch.
        for mode, fault in (("crash", "SIGKILL"), ("deadline", "SIGSTOP"), ("bad-id", "0")):
            if mode not in fixtures:
                continue
            target = fixtures[mode] / "isolated.lv2"
            shutil.copytree(isolated, target, ignore=shutil.ignore_patterns("bridge-host"))
            compile_to(target / "bridge-host", f"-DD6_TEST_FAULT={fault}", "host.cc", "-ldl", *pkg("lv2"))


def protocol(work, env):
    # Malformed control and fragmentation fields must not reach ACE run().
    hello = struct.pack("<IIQ", 0x01425144, 48000, 0) + bytes(2048)
    ack = struct.pack("<IIQ", 0x01524144, 48000, 0) + bytes(1024)
    packed = [[0.] * 256 for _ in range(2)]
    packed[0][240] = -65051.
    packed[1][120:128] = [8.5, 195., 1.5, 4.5, -21.75, 1.25, 1., 1.]
    packed[1][128:133] = [-65051., 120., 0., 0., 1.]
    def encode(vectors, sequence):
        header = struct.pack("<IIQ", 0x01425144, 48000, sequence)
        return header + b"".join(struct.pack("<256f", *v) for v in vectors)

    def rejected(packets, expected):
        result = subprocess.run([work / "isolated.lv2/bridge-host", str(os.getpid())], input=hello + packets,
                                capture_output=True, timeout=4, env=env, cwd=work)
        if result.returncode != 5 or result.stdout != ack + expected:
            raise RuntimeError(f"Bad packet response rc={result.returncode} {result.stderr!r}")

    for plane, index, bad in [(0, 240, 0.), (1, 132, 0.), (1, 131, 1.), (1, 37, math.nan),
                              (1, 133, -1.), (1, 134, 65536.), (1, 135, .5), (1, 136, math.nan),
                              (1, 120, -1.), (1, 126, .5), (1, 129, 1025.), (1, 130, 1.)]:
        vectors = [list(v) for v in packed]
        vectors[plane][index] = bad
        rejected(encode(vectors, 1), b"")

    # A two-fragment request cannot change controls, skip bytes, restart
    # a partial block or retrieve output before the DSP call.
    packed[1][129] = 121.
    first = encode(packed, 1)
    pending = struct.pack("<IIQ", 0x01524144, 48000, 1) + bytes(243 * 4)
    pending += struct.pack("<ff", -65051., -1.) + bytes(11 * 4)
    packed[1][130], packed[1][132] = 120., 0.
    for index, bad in [(130, 119.), (122, 2.), (132, 1.), (131, 1.), (136, 1.)]:
        vectors = [list(v) for v in packed]
        vectors[1][index] = bad
        rejected(first + encode(vectors, 2), pending)
    rejected(first + first, pending)
    # A large uint64 must survive the round trip, including the low bit.
    words = struct.unpack("<4H", struct.pack("<Q", 0xfedcba9876543211))
    packed[1][130], packed[1][132] = 0., 1.
    packed[1][133:137] = words
    result = subprocess.run([work / "isolated.lv2/bridge-host", str(os.getpid())],
                            input=hello + encode(packed, 1), capture_output=True, timeout=4, env=env, cwd=work)
    expected = pending[:16 + 245*4] + struct.pack("<4f", *words) + bytes(7 * 4)
    if result.returncode or result.stdout != ack + expected:
        raise RuntimeError("Lossy offline ID")
    print("PASS exact uint64 offline block and rejected fragment ID changes")
    print("PASS invalid marker, start, key, controls and fragment boundaries", flush=True)


def compare(work):
    def read(name, frames, meter=False):
        columns = 3 if meter else 2
        data = (work / (name + (".meters" if meter else ".f32"))).read_bytes()
        if len(data) != frames * columns * 4 or not all(math.isfinite(x) for x, in struct.iter_unpack("<f", data)):
            raise ValueError(f"Bad float32 data: {name}")
        return data

    for rate in (44100, 48000):
        for profile in ("mixed", "linked", "external", "keyonly", "sustained"):
            name = f"{rate}-{profile}"
            frames = 14017 if profile == "mixed" else 4320
            reference = read("direct-" + name, frames)
            result = read("isolated-" + name, frames + LATENCY)
            if result != bytes(LATENCY * 8) + reference:
                first = next(i for i, (x, y) in enumerate(zip(result, bytes(LATENCY * 8) + reference)) if x != y)
                raise RuntimeError(f"{name} first PCM difference at output frame {first // 8}")
            if profile == "keyonly":
                if any(reference):
                    raise RuntimeError("Sidechain audio leaked into silent main channels")
            elif not all(struct.unpack_from("<ff", reference)):
                raise RuntimeError("Missing first stereo impulse")
            if profile in ("mixed", "sustained"):
                split = read("split-" + name, frames)
                diff = [abs(x - y) for (x,), (y,) in zip(struct.iter_unpack("<f", reference),
                                                       struct.iter_unpack("<f", split))]
                if profile == "sustained" and split == reference:
                    raise RuntimeError("The negative control did not expose the ACE block sensitivity")
                if profile == "mixed" and split != reference:
                    raise RuntimeError(f"Native call boundaries changed mixed PCM at {rate}, max diff {max(diff)}")
                # ACE may snap its smoothed makeup gain at the end of a
                # native call. Report that independently of transport error.
                print(f"{name} direct with original vs split calls: max abs {max(diff):.9g}, "
                      f"changed samples {sum(v != 0 for v in diff)}")
            else:
                meters = read("direct-" + name, 36, True)
                wrapped = read("isolated-" + name, 40, True)
                if wrapped[4 * 3 * 4:] != meters:
                    raise RuntimeError(f"{name} meter mismatch")
            print("PASS", name, frames, "frames, compensated PCM SHA-256", hashlib.sha256(reference).hexdigest())
        if read(f"direct-{rate}-external", 4320) == read(f"direct-{rate}-linked", 4320):
            raise RuntimeError("Switching the external key had no effect")
        print(f"PASS {rate} Hz, 480 frames = {LATENCY * 1000 / rate:.6f} ms; key and 3 meters verified")

    reference = read("direct-48000-external", 4320)
    if read("cold", 4320)[1440 * 8:] == reference[1440 * 8:]:
        raise RuntimeError("Cold start did not expose the missing detector history")
    for mode in ("live", "reactivated"):
        if read(mode, 4320 + LATENCY) != bytes(LATENCY * 8) + reference:
            raise RuntimeError(f"{mode} differed from direct reference")
        if read(mode, 40, True)[4 * 3 * 4:] != read("direct-48000-external", 36, True):
            raise RuntimeError(f"{mode} meters differed from direct reference")
    if read("isolated-variable", 4320 + LATENCY) != bytes(LATENCY * 8) + read("direct-variable", 4320):
        raise RuntimeError("Variable live controls or delay mismatch")
    print("PASS live 64/120/128/160/240 and reactivation, exact stereo and 3 meters at 120")
    for mode in ("timeout", "crash"):
        result = read(mode, 4320 + LATENCY)
        if result != struct.pack("<ff", .375, -.25) * LATENCY + reference:
            raise RuntimeError(f"{mode} recovery was not aligned with the uninterrupted render")
    print("PASS dry delay, preserved controls and replay from a known start, cold suffix differs")


def check(work, root, sanitize, fixtures=None):
    private = work / "empty"
    private.mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=work, TMPDIR=work, LC_ALL="C", XDG_CONFIG_HOME=work,
               XDG_CACHE_HOME=work, XDG_DATA_HOME=work, LV2_PATH=private, LADSPA_PATH=private,
               ASAN_OPTIONS="detect_leaks=0")
    build(work, pinned(root), env, sanitize, fixtures)
    protocol(work, env)
    for mode in ("direct", "isolated", "fault"):
        subprocess.run([work / "driver", mode], check=True, env=env, cwd=work, timeout=20)
    worker = work / "isolated.lv2/bridge-host"
    disabled = work / "disabled"
    worker.rename(disabled)
    try:
        subprocess.run([work / "driver", "missing"], check=True, env=env, cwd=work, timeout=5)
    finally:
        disabled.rename(worker)
    compare(work)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lv2-root", type=Path, required=True, help="absolute Studio/lib/ardour9/LV2 path")
    parser.add_argument("--keep-under", type=Path, help="retain the new private run directory")
    parser.add_argument("--sanitize", action="store_true", help="ASan/UBSan for the pilot, not the Studio binary")
    args = parser.parse_args()
    if args.keep_under:
        directory = Path(tempfile.mkdtemp(prefix="ace-", dir=args.keep_under)).resolve()
        print(directory, flush=True)
        check(directory, args.lv2_root, args.sanitize)
    else:
        with tempfile.TemporaryDirectory(prefix="ace-") as directory:
            check(Path(directory).resolve(), args.lv2_root, args.sanitize)
