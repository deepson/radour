#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage a pinned yabridge tree and test diagnostics offline. Never launch Wine or a plugin."""
import argparse
import errno
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from report import explain
sys.path.insert(0, str(HERE.parent))
import build_bridge as common

REV = "7529c2d67330f7507649e903ce90782b58153a95"
SOURCE = "f293ee18dea102d1ee392b06763241f7cd8f70560c4ae239eb6d4ce55148eee0"
HEADER = Path("src/wine-host/bridges/vst2_priority.h")


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def command(root, *args, data=b""):
    return sp.run(args, cwd=root, env={"PATH": "/usr/bin", "LC_ALL": "C", "HOME": str(root),
                  "TMPDIR": str(root)}, input=data, stdout=sp.PIPE, check=True, timeout=100).stdout.decode()


def unpack(archive, digest, root, prefix):
    with archive.open("rb") as stream:
        require(hashlib.file_digest(stream, "sha256").hexdigest() == digest, f"unknown archive {archive}")
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode="r:gz") as src:
            for entry in src:
                name = Path(entry.name)
                require(not name.is_absolute() and ".." not in name.parts, "unexpected source path")
                if not entry.isfile() or not name.relative_to(name.parts[0]).is_relative_to(prefix):
                    continue
                dest = root.joinpath(*name.parts[1:])
                dest.parent.mkdir(parents=True, exist_ok=True)
                with dest.open("xb") as file:
                    file.write(src.extractfile(entry).read())


def stage(archive, root):
    root.mkdir(mode=0o700)
    unpack(archive, SOURCE, root, ".")
    helper = (root / "src/common/utils.h").read_text()
    require("bool set_realtime_priority(bool sched_fifo, int priority = 5) noexcept;" in helper,
            "unexpected startup priority")
    command(root, "/usr/bin/patch", "-p1", "--batch", "--fuzz=0", data=(HERE / "vst2.patch").read_bytes())
    shutil.copyfile(HERE / HEADER.name, root / HEADER)
    print("PASS patched VST2 Winelib source", REV, flush=True)


def check_report(text):
    rows = []
    for line in text.splitlines():
        require(line.startswith("LAB_VST2_RT ") and len(line) < 4000, "unexpected stderr")
        row = json.loads(line.split(" ", 1)[1])
        require(row["role"] == "winelib_vst2_audio" and row["schema"] == 1, "wrong role")
        for key in ("startup", "sync"):
            part = row[key]
            require(sum(r["count"] for r in part["outcomes"]) + part["overflow"] == part["attempts"],
                    "attempts not conserved")
        rows.append(row)
    idle, probe, many, race = rows
    require(not idle["blocks"] and not idle["startup"]["attempts"] and not idle["sync"]["attempts"], "idle")
    denied = dict(requested=5, count=1, success=False, errno=errno.EPERM, before=[0, 0, 0], after=[0, 0, 0])
    require(probe["blocks"] == 8192 and probe["startup"]["outcomes"] == [denied] and
            probe["startup"]["failures"] == 1, "startup")
    sync = probe["sync"]
    blocked, ok, invalid, mismatch, unknown = sync["outcomes"]
    require(sync["attempts"] == 12 and sync["failures"] == 9 and
            blocked == dict(denied, requested=40, count=8), "denied dynamic synchronization")
    require(ok == dict(denied, success=True, requested=60, errno=0, after=[1, 60, 0]), "accepted")
    require(invalid == dict(denied, requested=102, errno=errno.EINVAL, before=ok["after"], after=ok["after"]),
            "invalid priority")
    require(mismatch == dict(ok, requested=41, before=ok["after"]), "unchanged policy")
    require(unknown["before"] == unknown["after"] == [-1, -1, errno.EACCES] and not unknown["errno"],
            "readback error was attributed to setter")
    require(many["sync"]["overflow"] == 5 and many["sync"]["failures"] == 12 and
            many["sync"]["attempts"] == 13, "bounded outcomes")
    require(race["blocks"] == race["sync"]["attempts"] == 100000 and
            [r["count"] for r in race["sync"]["outcomes"]] == [1, 99999], "publication")
    pretty = "\n".join(explain(["[Wine STDERR] " + line for line in text.splitlines()]))
    for token in ("x8 FIFO/40 OTHER/0 -> OTHER/0 refused/EPERM",
                  "refused/EINVAL", "accepted/mismatch", "accepted/unverified",
                  "accepted/observed", "accepted/already-set", "overflow=5"):
        require(token in pretty, token)
    for bad in ("", text.replace('"attempts":12', '"attempts":11', 1)):
        try:
            list(explain(bad.splitlines()))
        except ValueError:
            continue
        raise RuntimeError("accepted a missing or damaged diagnostic")


def native(root, work):
    src = (root / "src/common/utils.cpp").read_text()
    start = src.index("bool set_realtime_priority(")
    (work / "setter.inc").write_text(src[start:src.index("\n}", start)+2])
    compiler = ["/usr/bin/g++", "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror", "-pthread",
                "-I", root / HEADER.parent, "-I", work]
    # The unlinked object has the real Linux calls. It is never executed.
    (work / "hot.cc").write_text('''#include "vst2_priority.h"
#include "setter.inc"
void process(lab_vst2::Priority& p, int priority) {
    lab_vst2::increment(p.blocks);
    if (priority) p.sync.attempt(priority, set_realtime_priority);
}
''')
    command(work, *compiler, "-c", "hot.cc", "-o", "hot.o")
    calls = {line.split()[-1] for line in command(work, "/usr/bin/nm", "-u", "hot.o").splitlines()}
    require(calls - {"__stack_chk_fail"} == {"sched_setscheduler", "sched_getscheduler", "sched_getparam", "__errno_location"},
            f"unexpected hot-path calls {calls}")
    command(work, *compiler, HERE / "test_priority.cc", "-o", "selftest")
    require("sched_setscheduler" not in command(work, "/usr/bin/nm", "-u", "selftest"), "real setter linked")
    result = sp.run([work / "selftest"], capture_output=True, check=True, cwd=work, timeout=10, env={})
    require(not result.stdout, "unexpected test output")
    check_report(result.stderr.decode())
    print("PASS native C++20, exact helper with mock setter, errno, observed policy, overflow and concurrent reads")


def compile_unit(root, work, archives):
    flags = []
    for name, (_, _, _, digest) in common.SOURCES.items():
        if name.startswith("yabridge"):
            continue
        unpack(archives / (name + ".tar.gz"), digest, work / name, "include")
        flags.extend(["-isystem", work / name / "include"])
    for filename in ("config.h", "version.h"):
        template = (root / "src/common/config" / (filename + ".in")).read_text()
        values = dict(common.CONFIG, VCS_VERSION="5.1.1-72-g7529c2d6")
        (work / filename).write_text(re.sub(r"@([A-Za-z0-9_]+)@", lambda m: values[m[1]], template))
    # No function2 archive here. A compile-only stand-in models the sole
    # move-only callable used by these headers. Never link this object.
    (work / "function2").mkdir()
    (work / "function2/function2.hpp").write_text("""#pragma once
#include <functional>
namespace fu2 { template<class T> using unique_function = std::move_only_function<T>; }
""")
    command(work, "/usr/bin/g++", "-std=c++23", "-m64", "-msse2", "-fPIC", "-fshort-wchar",
            "-pthread", "-include", "cstdint", "-Wno-attributes", "-Wno-ignored-attributes",
            "-D__WINE__", "-D__cdecl=__attribute__((ms_abi))", "-D_WIN32", "-D_WIN64", "-DWIN32", "-DNOMINMAX",
            "-D__WINE_WINSOCKAPI_STDLIB_H", "-D_WINSOCKAPI_", "-D__WINE_SAL_H__",
            "-D__IFileOperation_INTERFACE_DEFINED__", "-DASIO_MUTABLE_BUFFER=mutable_buffer",
            "-I", work, "-isystem", "/usr/include/wine/windows", "-isystem", "/usr/include/wine",
            "-isystem", root / "src/include", *flags, "-c", root / "src/wine-host/bridges/vst2.cpp",
            "-o", "vst2.o")
    require(b"LAB_VST2_RT" in (work / "vst2.o").read_bytes(), "diagnostics missing in object")
    print("PASS VST2 translation unit with system Wine headers and C++23 function2 stand-in. No link.")


def main():
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("archive", type=Path)
    cli.add_argument("--headers", type=Path, help="directory with the four offline C++ dependency archives")
    cli.add_argument("--out", type=Path, help="new directory for patched sources only")
    opt = cli.parse_args()
    with tempfile.TemporaryDirectory(prefix="vst2-priority-") as directory:
        work = Path(directory)
        root = work / "tree"
        stage(opt.archive, root)
        native(root, work)
        if opt.headers:
            compile_unit(root, work, opt.headers)
        if opt.out:
            shutil.copytree(root, opt.out)


if __name__ == "__main__":
    main()
