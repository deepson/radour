#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a Win64 click probe twice. Run only native tests, with optional synthetic XImage checks."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
INCLUDE = HERE.parents[3] / "libs/vst3"
DLL = "ClickProbe3.vst3"
CC = "/usr/bin/x86_64-w64-mingw32-g++"
ALLOWED = {
    "KERNEL32.dll": ["GetProcessHeap", "HeapAlloc", "HeapFree"],
    "msvcrt.dll": ["memcpy", "memset", "strcmp"],
    "GDI32.dll": "GetStockObject SetBkMode SetDCBrushColor SetTextColor".split(),
    "USER32.dll": (
        "BeginPaint CreateWindowExW DefWindowProcW DestroyWindow DrawTextW EndPaint FillRect "
        "GetCapture GetClientRect GetWindowLongPtrW InvalidateRect IsWindow LoadCursorW RegisterClassW "
        "ReleaseCapture SetCapture SetFocus SetWindowLongPtrW SetWindowPos UnregisterClassW"
    ).split(),
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def inspect(data):
    """Check the small, unbound PE32+ layout emitted by this build, without loading it."""
    def fields(fmt, offset):
        size = struct.calcsize("<" + fmt)
        check(offset + size <= len(data), "truncated PE")
        return struct.unpack_from("<" + fmt, data, offset)

    check(data[:2] == b"MZ", "DOS header")
    pe, = fields("I", 60)
    magic, machine, count, stamp, symbols_ptr, count_symbols, size, flags = fields("4sHHIIIHH", pe)
    check(magic == b"PE\0\0" and machine == 0x8664 and 0 < count <= 96 and flags & 0x2000, "AMD64 DLL")
    opt = pe + 24
    check(size >= 240 and fields("H", opt) == (0x20B,) and fields("I", opt + 108) == (16,), "PE32+")
    check(stamp == 0 and fields("I", opt + 16) == (0,), "timestamp or DLL entry point")
    dirs = [fields("II", opt + 112 + i * 8) for i in range(16)]
    check(not any(any(dirs[i]) for i in (9, 11, 13, 14)), "TLS, bound, delay or managed imports")
    sections = [fields("8xIIII12xI", opt + size + 40 * i) for i in range(count)]
    for _, _, stored, offset, _ in sections:
        check(offset + stored <= len(data), "truncated section")

    check(not symbols_ptr and not count_symbols and
          max(offset + stored for _, _, stored, offset, _ in sections) == len(data), "unexpected PE tail")

    def read(rva, n, executable=False):
        for _, base, stored, offset, attrs in sections:
            if base <= rva and rva + n <= base + stored:
                check(not executable or attrs & 0x20000000, "export outside code")
                pos = offset + rva - base
                return data[pos:pos+n]
        raise ValueError("unmapped RVA")

    def name(rva):
        out = bytearray()
        for i in range(128):
            ch = read(rva + i, 1)
            if ch == b"\0":
                return out.decode("ascii")
            out += ch
        raise ValueError("unterminated name")

    export, length = dirs[0]
    exp = read(export, 40)
    check(exp[4:8] == bytes(4), "export timestamp")
    base, funcs, names, targets, strings, indexes = struct.unpack_from("<6I", exp, 16)
    check(base == 1 and funcs == names == 3, "unexpected export count")
    exports = []
    code = set()
    for i in range(names):
        check(struct.unpack("<H", read(indexes + 2*i, 2)) == (i,), "export ordinal")
        symbol, = struct.unpack("<I", read(strings + 4*i, 4))
        fn, = struct.unpack("<I", read(targets + 4*i, 4))
        check(fn not in code and not export <= fn < export + length, "duplicate or forwarded export")
        read(fn, 1, executable=True)
        code.add(fn)
        exports.append(name(symbol))
    check(exports == ["ExitDll", "GetPluginFactory", "InitDll"], "VST3 exports")

    imports = {}
    table, length = dirs[1]
    check(length >= 20 * (len(ALLOWED) + 1), "import descriptor size")
    for pos in range(len(ALLOWED) + 1):
        lookup, timestamp, chain, library, addr = struct.unpack("<5I", read(table + 20 * pos, 20))
        if not any((lookup, timestamp, chain, library, addr)):
            break
        dll = name(library)
        check(dll in ALLOWED and dll not in imports and not timestamp and not chain, "unknown import library")
        symbols = []
        for i in range(len(ALLOWED[dll]) + 1):
            entry = read(lookup + i * 8, 8)
            check(entry == read(addr + i * 8, 8), "lookup and address tables differ")
            rva, = struct.unpack("<Q", entry)
            if not rva:
                break
            check(rva < 2**32, "ordinal import")
            symbols.append(name(rva + 2))
        imports[dll] = sorted(symbols)
    check(imports == ALLOWED, "unexpected import symbols")
    cid = bytes.fromhex("395aac717f32c1489fe48e105bc2c501")
    check(cid in data and b"Lab Click Probe 3" in data, "missing Windows class ID or plugin name")
    return dict(bits=64, exports=exports, imports=imports, windows_cid_bytes=cid.hex(),
                sha256=hashlib.sha256(data).hexdigest())


def build(out, observer=False):
    out.mkdir(mode=0o700, exist_ok=False)
    out = out.resolve(strict=True)
    flags = ["-std=c++17", "-O2", "-fno-fast-math", "-Wall", "-Wextra", "-Werror", "-isystem", INCLUDE]
    with tempfile.TemporaryDirectory(dir=out) as temp:
        private = Path(temp)
        env = dict(PATH="/usr/bin:/bin", HOME=temp, TMPDIR=temp, LC_ALL="C", TZ="UTC", SOURCE_DATE_EPOCH="0")

        def run(cmd, cwd=private):
            return subprocess.check_output(cmd, cwd=cwd, env=env, timeout=40, text=True)

        runs = []
        for sub in ("a", "second build"):
            work = private / sub
            work.mkdir()
            # Keep the PE basename constant: MinGW hashes it for the image base.
            run([CC, *flags, "-DUNICODE", "-fno-exceptions", "-fno-rtti", "-fno-threadsafe-statics",
                 "-fno-stack-protector", "-nostdlib", "-shared", "-s",
                 "-Wl,--entry,0,--no-insert-timestamp,--exclude-all-symbols", "-o", DLL,
                 HERE / "probe.cpp", "-luser32", "-lgdi32", "-lkernel32", "-lmsvcrt-os"], work)
            data = (work / DLL).read_bytes()
            info = inspect(data)
            runs.append(data)
        check(runs[0] == runs[1], "the two DLLs differ")
        run(["/usr/bin/g++", *flags, HERE / "test_logic.cpp", "-o", "logic"])
        result = run([private / "logic"]).strip()
        check(result.startswith("PASS native VST3"), "logic test did not finish")
        if observer:
            run(["/usr/bin/gcc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                 HERE / "observe.c", "-o", "observe", "-lXtst", "-lX11"])
            run([private / "observe", "--selftest"])  # local XImage, no XOpenDisplay
            shutil.copy(private / "observe", out / "observe")
            shutil.copy(HERE / "sequence.py", out / "sequence.py")
        (out / DLL).write_bytes(runs[0])
        (out / DLL).chmod(0o600)
        info.update(schema=1, compiler=run([CC, "--version"]).splitlines()[0],
                    identical_builds=2, native_logic=result, windows_executed=False, synthetic_pixels=observer)
        (out / "index.json").write_text(json.dumps(info, indent=2, sort_keys=True) + "\n")
        return info


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--out", type=Path, required=True, help="new directory for the VST3 module and report")
    parser.add_argument("--observer", action="store_true", help="also build a private XTest driver and test synthetic pixels")
    args = parser.parse_args()
    print(json.dumps(build(args.out, args.observer), indent=2, sort_keys=True))
