#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a diagnostic x86-64 VST2 Winelib host offline. No runtime or plugin execution."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess as sp
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import check
from check import require

# name, pinned git revision in upstream's wrap, SHA256 of local codeload archive
HEADERS = {
    "asio": ("ed6aa8a13d51dfc6c00ae453fc9fb7df5d6ea963",
             "9d4619e1ea963d3c72c8dc07d5d8c9c4fab67141990b4f8cb10e5d8ad2c83f42"),
    "bitsery": ("d1a47e06e2104b195a19c73b61f1d5c1dceaa228",
                "766e82e66c56dfa70f91728800428904028090aa3c6802c03eb1250e1fc1c401"),
    "function2": ("9e303865d14f1204f09379e37bbeb30c4375139a",
                  "698e86a5230567899422525cf7d53ef4bef5461eb1832b170a22a3d97b7eff78"),
    "ghc_filesystem": ("8a2edd6d92ed820521d42c94d179462bf06b5ed3",
                       "3742a0d47da885da0e671008d72e7de5b7dbc3ccd3eed731166268b52e176cd4"),
    "tomlplusplus": check.common.SOURCES["tomlplusplus-3.4.0"][2:],
}
COMPILER = "/usr/bin/wineg++"
VERSION = "5.1.1-72-g7529c2d6"
LAUNCHER = "yabridge-host.exe"
ELF = LAUNCHER + ".so"
SCRIPT_SHA = "c5a217656e2b1f7410135e3578a5b4c1992ed7f0adea9210cedef359f4fd1c26"
INPUT_SHA = "cfdcf1e3c437e710202a6533f4227dc6ab0cef507887dc80d90eb3de81a20e85"
HOST_SHA = "01235c057001d6e88891b0899d684bed80f298d4fe7b47d09f74a8e26155295c"
FLAGS = ["-m64", "-std=c++20", "-O2", "-fPIC", "-fvisibility=hidden", "-fvisibility-inlines-hidden",
         "-fstack-protector-strong", "-D_FORTIFY_SOURCE=2", "-msse2", "-include", "cstdint", "-UNDEBUG",
         "-DNOMINMAX", "-Wno-attributes", "-Wno-ignored-attributes", "-D__WINE_WINSOCKAPI_STDLIB_H",
         "-D_WINSOCKAPI_", "-D__IFileOperation_INTERFACE_DEFINED__", "-D__WINE_SAL_H__",
         "-Isrc/common/config", "-Isrc/include"]
LINK = ["-m64", "-mwindows", "-s", "-Wl,-z,relro,-z,now,-z,noexecstack,--build-id=sha1",
        "-lrt", "-lole32", "-lpthread", "-lxcb"]
LIBS = {"librt.so.1", "libpthread.so.0", "libxcb.so.1", "libdl.so.2", "libstdc++.so.6", "libm.so.6",
        "libc.so.6", "ld-linux-x86-64.so.2", "libgcc_s.so.1"}


def sha(file):
    require(stat.S_ISREG(file.lstat().st_mode), f"not a regular file {file}")
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def metadata(path, rev, digest):
    require(sha(path) == digest, f"unknown archive {path.name}")
    with tarfile.open(path, "r:gz") as src:
        require(src.pax_headers.get("comment") == rev, f"wrong PAX revision {path.name}")
    return {"file": path.name, "revision": rev, "sha256": digest}


def environment(root):
    return {"PATH": "/usr/bin", "HOME": str(root), "TMPDIR": str(root),
            "LANG": "C", "LC_ALL": "C", "TZ": "UTC", "SOURCE_DATE_EPOCH": "1"}


def dump(file, info):
    with file.open("x") as stream:
        json.dump(info, stream, sort_keys=True, indent=2)
        stream.write("\n")


def tree_hash(root):
    index = hashlib.sha256()
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink(), "linked build input")
        if not path.is_dir():
            index.update((sha(path) + " " + path.relative_to(root).as_posix() + "\n").encode())
    return index.hexdigest()


def prepare(work, output):
    upgrade = work / "bridge-upgrade"
    archive = upgrade / "yabridge-7529c2d6-source.tar.gz"
    sources = {"yabridge": metadata(archive, check.REV, check.SOURCE)}
    output.mkdir(mode=0o700)
    root = output / "tree"
    check.stage(archive, root)
    flags = list(FLAGS)
    for name, (rev, digest) in HEADERS.items():
        wrap = (root / f"subprojects/{name}.wrap").read_text()
        require(re.findall(r"^revision\s*=\s*(\w+)$", wrap, re.M) == [rev], f"wrong {name}.wrap")
        src = (work / "bridge-rt/tomlplusplus-3.4.0.tar.gz" if name == "tomlplusplus"
               else upgrade / "headers-61" / f"{name}-{rev}.tar.gz")
        sources[name] = metadata(src, rev, digest)
        include = "asio/include" if name == "asio" else "include"
        folder = root / "headers" / name
        check.unpack(src, digest, folder, include)
        require((folder / include).is_dir(), f"missing {name} headers")
        flags.append("-I" + str((folder / include).relative_to(root)))
    for header in ("config.h", "version.h"):
        file = root / "src/common/config" / header
        values = dict(check.common.CONFIG, VCS_VERSION=VERSION)
        file.write_text(re.sub(r"@(\w+)@", lambda m: values[m[1]], file.with_suffix(".h.in").read_text()))
    meson = (root / "src/wine-host/meson.build").read_text()
    block = meson.split("host_sources = files(", 1)[1].split(")", 1)[0]
    units = [str((root / "src/wine-host" / path).resolve(strict=True).relative_to(root))
             for path in re.findall(r"'([^']+\.cpp)'", block)]
    require(len(units) == len(set(units)) == 17 and "src/wine-host/bridges/vst2.cpp" in units,
            "unexpected VST2 host units")
    info = {"schema": 1, "sources": sources, "patch": sha(HERE / "vst2.patch"),
            "instrumentation": sha(HERE / "vst2_priority.h"), "tree": tree_hash(root),
            "compiler": COMPILER, "flags": flags, "link": LINK, "units": units,
            "tools": {name: sha(Path("/usr/bin", name).resolve(strict=True)) for name in
                      ("g++", "wineg++", "winebuild", "as", "ld", "strip")}}
    dump(output / "inputs.json", info)
    require(sha(output / "inputs.json") == INPUT_SHA, "unexpected toolchain or compile plan")
    print("PASS 6 pinned archives, PAX, 5 wrap revisions, 17 Winelib VST2 sources", info["tree"])


def imports(data, offset):
    """Wine ELF contains a PE32+ import table relative to __wine_spec_nt_header."""
    def fields(fmt, position):
        return struct.unpack_from("<" + fmt, data, offset + position)

    def string(position):
        end = data.index(b"\0", offset + position, offset + position + 256)
        return data[offset + position:end].decode("ascii")

    require(fields("4sH", 0) == (b"PE\0\0", 0x8664) and fields("H", 24) == (0x20b,), "wrong PE machine")
    base, size = fields("II", 144)
    require(base and 40 <= size <= 65536, "bad Wine import directory")
    result = {}
    for i in range(min(32, size // 20)):
        lookup, _, _, name, address = fields("IIIII", base + 20 * i)
        if not any((lookup, name, address)):
            return result
        library = string(name).lower()
        require(lookup and address and library not in result, "malformed import")
        calls = []
        for j in range(1024):
            ref, = fields("Q", lookup + 8 * j)
            if not ref:
                break
            calls.append(f"#{ref & 0xffff}" if ref >> 63 else string(ref + 2))
        else:
            raise RuntimeError("unterminated thunk table")
        require(calls, "empty import")
        result[library] = sorted(calls)
    raise RuntimeError("unterminated directory")


def inspect(root, diagnostic=True):
    script, host = root / LAUNCHER, root / ELF
    require(sha(script) == SCRIPT_SHA and os.access(script, os.X_OK), "unexpected Winelib launcher")
    info = check.command(root, "/usr/bin/readelf", "-W", "-l", "-h", "-d", "--dyn-syms", str(host))
    require("ELF64" in info and "X86-64" in info and "DYN (Shared object file)" in info, "wrong target")
    require("GNU_RELRO" in info and re.search(r"GNU_STACK[^\n]* RW ", info) and
            not re.search(r"\((RPATH|RUNPATH|TEXTREL)\)", info), "unsafe ELF layout")
    needed = sorted(re.findall(r"\(NEEDED\).*?\[(.*?)\]", info))
    require(set(needed) <= LIBS and {"libxcb.so.1", "libstdc++.so.6", "libc.so.6"} <= set(needed),
            f"unexpected ELF dependencies {needed}")
    symbol = int(re.search(r"\d+:\s+([0-9a-f]+).* __wine_spec_nt_header$", info, re.M)[1], 16)
    segments = [line.split() for line in info.splitlines() if line.strip().startswith("LOAD ")]
    offset, = [int(x[1], 16) + symbol - int(x[2], 16) for x in segments
               if int(x[2], 16) <= symbol < int(x[2], 16) + int(x[4], 16)]
    data = host.read_bytes()
    windows = imports(data, offset)
    required = {"kernel32.dll", "user32.dll", "ole32.dll"}
    require(required <= set(windows) <= required | {"shell32.dll", "ntdll.dll", "gdi32.dll"},
            f"unexpected Windows imports {list(windows)}")
    require({"CreateThread", "TerminateProcess", "WaitForSingleObject"} <= set(windows["kernel32.dll"]),
            "missing Winelib thread primitives")
    if diagnostic:
        require(b"LAB_VST2_RT " in data and VERSION.encode() in data, "missing instrumentation/version")
        require("BIND_NOW" in info and os.access(host, os.X_OK) and sha(host) == HOST_SHA,
                "diagnostic host differs from verified build")
        for symbol in ("sched_setscheduler", "sched_getscheduler", "sched_getparam", "__assert_fail"):
            require(re.search(r"UND " + symbol + r"@", info), f"missing {symbol}")
    return {"sha256": {file.name: sha(file) for file in (script, host)}, "needed": needed, "imports": windows,
            "versions": sorted(set(re.findall(r"@((?:GLIBCXX|GLIBC|CXXABI|GCC)_[0-9.]+)", info)))}


def build(output, jobs):
    require(sha(output / "inputs.json") == INPUT_SHA, "unexpected toolchain or compile plan")
    info = json.loads((output / "inputs.json").read_text())
    root = output / "tree"
    require(tree_hash(root) == info["tree"], "modified source or header")
    require(sha(HERE / "vst2.patch") == info["patch"] and sha(HERE / "vst2_priority.h") == info["instrumentation"],
            "patch changed since preparation")
    for tool, digest in info["tools"].items():
        require(sha(Path("/usr/bin", tool).resolve(strict=True)) == digest, f"tool changed {tool}")

    def command(*args):
        sp.run([COMPILER, *args], cwd=root, env=environment(scratch), timeout=200,
               stdin=sp.DEVNULL, check=True)

    def compile_one(i):
        print(info["units"][i], flush=True)
        command(*info["flags"], f"-frandom-seed=unit{i}", "-c", info["units"][i], "-o", objects[i])

    with tempfile.TemporaryDirectory(dir=output, prefix="objects-") as workdir:
        scratch = Path(workdir)
        objects = [scratch / f"unit{i:02d}.o" for i in range(len(info["units"]))]
        with ThreadPoolExecutor(max_workers=jobs) as pool:
            list(pool.map(compile_one, range(len(objects))))
        results = []
        for name in ("first", "second"):
            folder = scratch / name
            folder.mkdir()
            command(*objects, *LINK, "-o", folder / LAUNCHER)
            results.append(inspect(folder))
        require(results[0] == results[1], "the two links differ")
        dest = output / "host"
        if dest.exists():
            require(inspect(dest) == results[0], "independent rebuild differs")
            print("PASS independent rebuild, same two files")
        else:
            shutil.copytree(scratch / "first", dest)
            dump(output / "host.json", dict(results[0], inputs_sha256=sha(output / "inputs.json")))
        print(json.dumps(results[0]["sha256"], indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--work", type=Path, required=True, help="directory with bridge-rt and bridge-upgrade")
    parser.add_argument("action", choices=("prepare", "build", "verify"))
    args = parser.parse_args()
    work = args.work.resolve(strict=True)
    output = work / "bridge-upgrade/priority-built-61"
    if args.action == "prepare":
        prepare(work, output)
    elif args.action == "build":
        build(output, 2)
    else:
        expected = json.loads((output / "host.json").read_text())
        require(inspect(output / "host") == {k: v for k, v in expected.items() if k != "inputs_sha256"}
                and expected["inputs_sha256"] == sha(output / "inputs.json") == INPUT_SHA,
                "host metadata mismatch")
        print("PASS static Winelib pair verification")


if __name__ == "__main__":
    main()
