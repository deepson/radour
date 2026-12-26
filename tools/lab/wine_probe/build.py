#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a VST2 fixture and measure the native Linux control only. Never invoke Wine."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
INCLUDE = HERE.parents[2] / "libs/ardour"
CASES = [(48000, 128, 4, 192), (44100, 131, 1, 50), (96000, 32, 16, 200)]


def check(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def inspect_dll(path, width):
    """Parse only PE data, including the export and import descriptors."""
    data = path.read_bytes()
    check(data[:2] == b"MZ" and width in (32, 64), "expected PE DLL")
    start, = struct.unpack_from("<I", data, 60)
    magic, machine, count, timestamp, _, _, size, flags = struct.unpack_from("<4sHHIIIHH", data, start)
    check(magic == b"PE\0\0" and machine == (0x8664 if width == 64 else 0x14c)
          and flags & 0x2000 and 1 <= count <= 96 and not timestamp, "invalid PE metadata")
    optional = start + 24
    check(struct.unpack_from("<H", data, optional)[0] == (0x20b if width == 64 else 0x10b),
          "wrong optional header")
    check(not struct.unpack_from("<I", data, optional + 16)[0], "unexpected DLL initialization")
    directory = optional + (112 if width == 64 else 96)
    sections = [struct.unpack_from("<8xIIII", data, optional + size + 40 * i) for i in range(count)]

    def read(rva, length):
        for _, base, stored, offset in sections:
            if base <= rva and rva + length <= base + stored:
                p = offset + rva - base
                check(p + length <= len(data), "truncated PE section")
                return data[p:p + length]
        raise ValueError("unmapped PE data")

    exports, _, imports, _ = struct.unpack_from("<IIII", data, directory)
    check(not imports or read(imports, 20) == bytes(20), "unexpected DLL imports")
    for slot in (9, 13):  # TLS callbacks and delay-load imports.
        check(not any(struct.unpack_from("<II", data, directory + slot * 8)), "unexpected PE initialization")
    functions, names, function_table, name_table, ordinals = struct.unpack_from("<IIIII", read(exports, 40), 20)
    check(functions == names == 1 and read(ordinals, 2) == bytes(2), "expected one VST export")
    name, = struct.unpack("<I", read(name_table, 4))
    fn, = struct.unpack("<I", read(function_table, 4))
    check(read(name, 14) == b"VSTPluginMain\0" and read(fn, 1), "missing VSTPluginMain")
    return {"bits": width, "sha256": digest(path), "exports": ["VSTPluginMain"],
            "windows_executed": False, "imports": []}


def reference(block, instances, cycles):
    state = struct.pack("<" + "f" * instances, *(0.5 if i % 2 == 0 else 1.0 for i in range(instances)))
    packets = []
    for bank in range(17):
        out = []
        for channel in (0, 1):
            for i in range(block):
                x = ((73 * (i + channel * block) + bank * 59 + 31 * channel) % 1023 - 511) / 512
                for factor in range(0, instances, 2):
                    x *= 0.5
                out.append(x)
        packets.append(struct.pack("<" + "f" * len(out), *out))
    pcm = hashlib.sha256()
    for i in range(cycles):
        pcm.update(packets[i % len(packets)])
    return pcm.hexdigest(), hashlib.sha256(state).hexdigest()


def verify(report, case):
    rate, block, n, cycles = case
    check(tuple(report[k] for k in ("sample_rate", "block_size", "instances", "cycles")) == tuple(case),
          "wrong benchmark conditions")
    pcm, state = reference(block, n, cycles)
    check(report["pcm_sha256"] == pcm, "independent stereo reference differs")
    check(report["state_sha256"] == report["restored_sha256"] == state, "parameter restore differs")
    check(report["budget_floor_ns"] == block * 10**9 // rate and not report["dropped"], "budget mismatch")
    rows = report["finish_ns"]
    count = late = last = 0
    for ns, frequency in rows:
        check(type(ns) is int and ns > last and type(frequency) is int and frequency >= 1, "invalid timing histogram")
        last = ns
        count += frequency
        if ns * rate > block * 10**9:
            late += frequency
    check(count == cycles and late == report["deadline_misses"], "loss or incorrect deadline count")
    for name, p in (("p50", 500), ("p95", 950), ("p99", 990), ("p999", 999), ("max", 1000)):
        total = 0
        for ns, frequency in rows:
            total += frequency
            if total * 1000 >= cycles * p:
                check(report["finish"][name] == ns, "wrong nearest-rank statistic")
                break
    check(report["xruns"] is None and report["gui"] is False, "invalid hardware or GUI claim")


def environment(root):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "OPENSSL_CONF": "/dev/null"}
    for key in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR", "XDG_CACHE_HOME", "TMPDIR"):
        directory = root / key
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    return env


def build(path, cases):
    path.mkdir(mode=0o700, exist_ok=False)
    root = path.resolve(strict=True)
    env = environment(root)

    def invoke(cmd, timeout=60):
        return subprocess.check_output(cmd, cwd=root, env=env, timeout=timeout)

    common = ["-O2", "-fno-fast-math", "-Wall", "-Wextra", "-Werror", "-I", INCLUDE]
    c = ["-std=c11", *common, "-shared", HERE / "gain.c"]
    dlls = []
    for target, bits in (("x86_64", 64), ("i686", 32)):
        output = root / f"Gain{bits}.dll"
        # GNU PE ld derives the default image base from its output argument.
        # Always pass just the basename, regardless of the private staging path.
        invoke([f"/usr/bin/{target}-w64-mingw32-gcc", *c, "-ffreestanding", "-nostdlib",
                "-Wl,--entry,0,--no-insert-timestamp", "-o", output.name])
        dlls.append(inspect_dll(output, bits))
    invoke(["/usr/bin/gcc", *c, "-fPIC", "-fvisibility=hidden", "-o", "ProbeNative.so"])
    for name, options in (("probe-native", []), ("probe-yabridge", ["-DLAB_PROBE_BRIDGE"])):
        invoke(["/usr/bin/g++", "-std=c++17", *common, *options, HERE / "host.cc", "-o", name,
                "-ldl", "-lcrypto"])
    hashes = {p.name: digest(p) for p in root.iterdir() if p.is_file()}
    runs = []
    for i, case in enumerate(cases):
        report = json.loads(invoke([root / "probe-native", *map(str, case)], timeout=30 + case[1] * case[3] / case[0]))
        check(report["backend"] == "native-fixture", "wrong measurement backend")
        verify(report, case)
        payload = json.dumps(report, sort_keys=True) + "\n"
        filename = f"native-{i}.json"
        (root / filename).write_text(payload, encoding="utf-8")
        runs.append({"file": filename, "case": case, "policy": report["scheduler_before"],
                     "late": report["deadline_misses"], "p99_finish_ns": report["finish"]["p99"],
                     "pcm_sha256": report["pcm_sha256"]})
    index = {"schema": 1, "dlls": dlls, "sha256": hashes, "runs": runs, "wine_executed": False}
    (root / "index.json").write_text(json.dumps(index, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return index


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--out", required=True, type=Path, help="new directory inside a private work area")
    parser.add_argument("--case", type=int, nargs=4, metavar=("RATE", "BLOCK", "INSTANCES", "CYCLES"),
                        action="append", help="repeat to replace the default three native cases")
    args = parser.parse_args()
    for rate, block, n, cycles in args.case or CASES:
        check(8000 <= rate <= 192000 and 8 <= block <= 8192 and 1 <= n <= 16 and 1 <= cycles <= 10**6,
              "case out of range")
    print(json.dumps(build(args.out, args.case or CASES), indent=2, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, struct.error, subprocess.SubprocessError) as error:
        sys.exit(f"wine_probe: {error}")
