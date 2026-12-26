# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private D5 worker against a trusted existing Linux Waf tree."""
import ast
from pathlib import Path
import re
import subprocess

from safety import read_file, require, write_new


# A single test suite launches many independent processes. A relink between
# them must not replace the implementation behind the worker's C++ headers.
LIBS = {"ardour": "ardour", "evoral": "evoral", "pbd": "pbd", "temporal": "temporal",
        "midipp": "midi++2", "audiographer": "audiographer", "ptformat": "ptformat",
        "suil": "tk/suil", "ardourcp": "ctrl-interface/control_protocol"}


def stage_libraries(build, private, env):
    private.mkdir(mode=0o700)
    names = {}
    for name, folder in LIBS.items():
        path = build / "libs" / folder / f"lib{name}.so"
        # Read the real build artifact, never a version symlink. Extract the
        # SONAME from the private copy and constrain it to a single filename.
        temp = private / path.name
        write_new(temp, read_file(path, limit=128 << 20))
        dynamic = subprocess.check_output(["readelf", "-d", temp], text=True, env=env)
        match = re.search(r"\(SONAME\).*?\[([^]]+)\]", dynamic)
        soname = match.group(1) if match else path.name
        require(re.fullmatch(re.escape(path.name) + r"(?:\.[0-9]+)*", soname), "Unexpected Waf library name")
        if soname != path.name:
            temp.rename(private / soname)
        names[name] = soname
    return names


def session_header(build):
    # This CLI accepts a trusted in-tree Waf build. A different checkout's
    # Session layout can make even an inline accessor read the wrong member.
    header = build.parent / "libs/ardour/ardour/session.h"
    data = read_file(header)
    require(header.stat().st_mtime_ns <= (build / "libs/ardour/libardour.so").stat().st_mtime_ns,
            "The Session header is newer than libardour. Use a matching completed build")
    return data


def compile_worker(root, build, binary, env, sanitize=False):
    source = build.parent
    header = session_header(build)
    private = binary.parent / "runtime"
    names = stage_libraries(build, private, env)
    env = dict(env, LD_LIBRARY_PATH=private)
    cache = {}
    for line in read_file(build / "c4che/_cache.py").decode().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    includes = [source, source / "libs/ardour/test"]
    for base in (source / "libs", build / "libs"):
        includes.append(base)
        for folder in (base, base / "ctrl-interface"):
            includes.extend(p for p in folder.iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    includes.append(root / "libs/ardour")  # D5 header fallback for pre-integration builds
    cmd = cache["CXX"] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    cmd += cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    cmd += ["-D" + d for d in cache["DEFINES"]]
    if sanitize:
        cmd = ["clang++"] + [v for v in cmd[1:] if v not in ("-fstrength-reduce", "-fshow-column")]
        cmd += ["-O0", "-fsanitize=address,undefined", "-fno-omit-frame-pointer"]
    symbols = subprocess.check_output(["nm", "-D", "-C", "--defined-only", private / names["ardour"]],
                                      text=True, env=env)
    linked = "ARDOUR::AudioTrackFreeze::render(" in symbols
    if not linked:
        cmd.append("libs/ardour/audio_track_freeze.cc")
    cmd += [str(Path(__file__).with_name(name)) for name in ("worker.cc", "incremental.cc")]
    cmd.append(source / "libs/ardour/test/test_ui.cc")
    if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
        cmd.append(source / "libs/ardour/test/dummy_lxvst.cc")
    cmd.append("-L" + str(private))
    for lib in ("ardour", "evoral", "temporal", "pbd"):
        cmd.append("-l:" + names[lib])
    cmd += subprocess.check_output(
        ["pkg-config", "--libs", "giomm-2.4", "libxml-2.0", "lilv-0", "sndfile"], text=True, env=env).split()
    # Resolve the panners' control protocol library and ACE's Cairo dependency before isolation.
    cmd += ["-Wl,--no-as-needed", "-l:" + names["ardourcp"], "-lcairo", "-Wl,--as-needed"]
    subprocess.run(cmd + ["-o", binary], cwd=root, env=env, check=True)
    require(session_header(build) == header, "Session layout changed while compiling the worker")
    return "libardour" if linked else "local"
