# SPDX-License-Identifier: GPL-3.0-or-later
"""Probe the unapplied core patch with existing Linux objects. No Waf or install."""
import argparse
import ast
import hashlib
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile

import bootstrap
import session

HERE = Path(__file__).resolve().parent
UNITS = ("session", "session_export", "plugin_insert", "lv2_plugin", "export_graph_builder", "export_handler")
SOURCES = ["libs/ardour/" + stem + ".cc" for stem in UNITS] + [
    "libs/ardour/ardour/session.h", "libs/ardour/ardour/export_graph_builder.h", "session_utils/export.cc"]


def stage(work, tree):
    src = work / "src"
    for name in SOURCES:
        target = src / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(tree / name, target)
    contract = src / "tools/lab/bridge/lv2"
    contract.mkdir(parents=True)
    shutil.copyfile(HERE / "offline.h", contract / "offline.h")
    cli = (src / "session_utils/export.cc").read_text()
    if not all(token in cli for token in ("wait_for_auto_connect", "export_session (s, outfile, settings) == 0", "return result;")):
        raise ValueError("Expected the integrated CLI which propagates export_session's return value")
    subprocess.run(["git", "apply", "--whitespace=error-all", "--no-index", HERE / "fail-closed.patch"], cwd=src, check=True,
                   env={"PATH": "/usr/bin:/bin", "HOME": str(work), "LC_ALL": "C"})


def cues(work, tree):
    """Build the one required Rust archive without opening the shared target."""
    local = tree.parent.parent / "work"
    cargo = work / "cargo"
    bins = local / "rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin"
    root = work / "cues"
    rust = tree / "rust-daw"
    shutil.copytree(rust / "crates/cues/src", root / "crates/cues/src")
    shutil.copyfile(rust / "crates/cues/Cargo.toml", root / "crates/cues/Cargo.toml")
    manifest = (rust / "Cargo.toml").read_text().split("[workspace.dependencies]")[0] + "[profile.dev]\ndebug = 0\n"
    (root / "Cargo.toml").write_text(re.sub(r'(?m)^((?:default-)?members) = .*', r'\1 = ["crates/cues"]', manifest))
    lock = (rust / "Cargo.lock").read_text()
    (root / "Cargo.lock").write_text(lock)
    idx = Path("index.crates.io-1949cf8c6b5b557f")
    files = [Path("index") / idx / "config.json"]
    for key in ("regex", "regex-automata", "regex-syntax", "memchr", "aho-corasick"):
        version = re.search(r'name = "' + key + r'"\nversion = "(.*?)"', lock)[1]
        files += [Path("cache") / idx / f"{key}-{version}.crate",
                  Path("index") / idx / ".cache" / key[:2] / key[2:4] / key]
    for name in files:
        dest = cargo / "registry" / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(local / "cargo/registry" / name, dest)
    env = dict(PATH=f"{bins}:/usr/bin:/bin", HOME=work, TMPDIR=work, CARGO_HOME=cargo, CARGO_TARGET_DIR=work / "rust")
    subprocess.run([bins / "cargo", "build", "--offline", "-j1", "-p", "daw-cues"], env=env, cwd=root, check=True)
    return work / "rust/debug/libdaw_cues.a"


def build(work, tree):
    src = work / "src"
    build_dir = tree / "build"
    libs = build_dir / "libs"
    native = libs / "ardour"
    env = dict(PATH="/usr/bin:/bin", HOME=work, TMPDIR=work, LC_ALL="C", XDG_CACHE_HOME=work)
    cache = {}
    for line in (build_dir / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXXFLAGS", "DEFINES", "DATADIR", "SYSCONFDIR") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    includes = [src, src / "libs/ardour", tree / "libs/ardour", native, tree / "session_utils",
                tree / "libs/ctrl-interface/control_protocol", tree / "libs", libs, libs / "pbd"]
    for parent in (tree / "libs", tree / "libs/tk"):
        includes.extend(sorted(p for p in parent.iterdir() if p.is_dir()))
    for key, values in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(values)
    flags = ["g++", *["-I" + str(p) for p in dict.fromkeys(includes)], *cache["CXXFLAGS"],
             *["-D" + d for d in cache["DEFINES"]], '-DPACKAGE="ardour9"', '-DLIBARDOUR="ardour9"',
             f'-DDATA_DIR="{cache["DATADIR"]}"', f'-DCONFIG_DIR="{cache["SYSCONFDIR"]}"',
             '-DLOCALEDIR="/empty"', "-DLIBARDOUR_DLL_EXPORTS=1", "-Wno-deprecated-declarations",
             '-DUTILNAME="dawlab9-export"', '-DVERSIONSTRING="D6-probe"', "-O0", "-g0", "-fPIC"]

    def compile_one(source, obj):
        print("compile", source.name, flush=True)
        subprocess.run([*flags, "-c", source, "-o", obj], check=True, env=env, cwd=work)

    def dependencies(file):
        text = subprocess.check_output(["readelf", "-d", file], text=True, env=env)
        return ["-l:" + name for name in re.findall(r"NEEDED.*?\[([^]]+)\]", text)
                if not name.startswith("ld-linux")]

    # Reuse of the other local objects is restricted to this layout. A normal
    # integrator build must rebuild all dependents on both changed headers.
    layout = work / "layout.cc"
    layout.write_text('#include "ardour/session.h"\n'
                      'char session_size[sizeof(ARDOUR::Session)];\n'
                      'char rate_offset[__builtin_offsetof(ARDOUR::Session, _base_sample_rate)];\n')
    sizes = []
    for label, args in (("original", [flags[0], *flags[3:]]), ("patched", flags)):
        obj = work / f"{label}.o"
        subprocess.run([*args, "-fno-access-control", "-Wno-invalid-offsetof",
                        "-c", layout, "-o", obj], check=True, env=env, cwd=work)
        table = subprocess.check_output(["nm", "-S", obj], text=True, env=env)
        sizes.append({name: int(size, 16) for size, name in re.findall(
            r" ([0-9a-f]+) B (session_size|rate_offset)$", table, re.M)})
    if len(sizes[0]) != 2 or sizes[0] != sizes[1]:
        raise RuntimeError(f"Cannot mix Session layouts: {sizes}")
    print("PASS local layout check", sizes[0], flush=True)

    changed = {}
    for name in UNITS:
        old = native / (name + ".cc.1.o")
        if not old.is_file():
            raise ValueError(f"No matching local object: {old}")
        new = work / old.name
        compile_one(src / "libs/ardour" / (name + ".cc"), new)
        changed[old] = new
    objects = [changed.get(p, p) for p in sorted(native.glob("*.1.o"))]
    archives = sorted(native.glob("*.a")) + [cues(work, tree)]
    archives += [libs / "fluidsynth/liblibfluidsynth.a", libs / "libltc/liblibltc.a"]
    archives += [libs / f for f in ("lua/libliblua.a", "staffpad/libstaffpad.a",
                                    "zita-resampler/libzita-resampler.a", "zita-convolver/libzita-convolver.a")]
    link_dirs = [work, libs / "tk/suil", libs / "ctrl-interface/control_protocol", *sorted(libs.glob("*"))]
    dirs = ["-L" + str(p) for p in link_dirs if p.is_dir()]
    command = ["g++", "-shared", "-Wl,-soname,libardour.so.3", *objects, *dirs, "-Wl,--start-group",
               *archives, "-Wl,--end-group", *dependencies(native / "libardour.so"), "-o", work / "libardour.so.3"]
    subprocess.run(command, env=env, cwd=work, check=True)
    compile_one(src / "session_utils/export.cc", work / "export.o")
    cli = build_dir / "session_utils"
    subprocess.run(["g++", work / "export.o", cli / "common.cc.1.o", *dirs, *dependencies(cli / "dawlab9-export"),
                    "-o", work / "dawlab9-export"], cwd=work, env=env, check=True)


def identity(path):
    stat = path.stat()
    return (stat.st_dev, stat.st_ino, stat.st_ctime_ns, stat.st_mtime_ns, hashlib.sha256(path.read_bytes()).digest())


def require(condition, label, log=""):
    if not condition:
        raise RuntimeError(f"{label}\n{log}")


def exercise(root, box, tree, build_dir, index):
    # No D6_ACE_EXPORT_TOKEN and no strict.publish here. Ardour and the
    # actual CLI must protect the file, independently of any Python checks.
    binds = session.runtime(box, index) + ["--ro-bind", HERE / "core_probe.lua", "/probe.lua"]
    fixture = root / "case"
    reference = fixture / "direct-insert-saved.wav"
    wet = session.d6.pcm(reference, session.d6.FRAMES)
    require(hashlib.sha256(wet).hexdigest() == "0d22bbabdfc235b2739b81769cde28c9a0af37b955f7ecd8a22660dc3c1c45ec",
            "Wrong stereo reference")
    # The fixture's float reference already includes a -6.02 dB fader.
    # Undo it for Voice FX in a single-track bounce.
    stereo = session.d6.reference_audio()["float"]
    dry = tuple(b"".join(struct.pack("<f", pair[ch] * 2) for pair in struct.iter_unpack("<ff", stereo))
                for ch in range(2))
    peers = root / "peers"
    paths = dict(direct=root / "reference", isolated=root / "lv2", missing=root / "missing", lua=fixture / "empty")
    paths.update({key: peers / key for key in ("crash", "deadline", "bad-id")})

    def trial(action, kind, stock=False, output="existing"):
        label = f"{'stock' if stock else 'patch'}-{action}-{kind}-{output}"
        case = root / label
        (case / "empty").mkdir(parents=True)
        (case / ".d6-dummy").touch()
        shutil.copytree(fixture / "Voice", case / "Voice")
        audio = case / "Voice/interchange/Voice/audiofiles"
        source = audio / "test.wav"
        original = identity(source)
        runtime = list(binds)
        library = tree / "build/libs/ardour/libardour.so" if stock else build_dir / "libardour.so.3"
        cli = tree / "build/session_utils/dawlab9-export" if stock else build_dir / "dawlab9-export"
        for name, file in (("libardour.so.3", library), ("utils/dawlab9-export", cli)):
            runtime[runtime.index("/pkg/" + name) - 1] = file.resolve(strict=True)
        snapshot = ("direct" if kind == "direct" else "isolated") + "-insert-saved"
        if kind == "lua":
            # Make the conventional LuaProc visible only on ARDOUR_DATA_PATH.
            scripts = case / "scripts"
            scripts.mkdir()
            shutil.copyfile(HERE / "core_failure.lua", scripts / "core_failure.lua")
            snapshot = "Voice"
            setup = session.sandbox(case, runtime, "prepare", paths[kind])
            setup[setup.index("ARDOUR_DATA_PATH") + 1] = "/case"
            log = invoke(case, setup, ["/pkg/luasession", "/probe.lua", snapshot, "install"], 0)
            require("D8 installed" in log, label, log)
        cmd = session.sandbox(case, runtime, "trial", paths[kind])
        cmd += ["--setenv", "LD_BIND_NOW", "1"]
        if kind == "lua":
            cmd[cmd.index("ARDOUR_DATA_PATH") + 1] = "/case"
        success = stock or (kind in ("direct", "isolated") and output not in ("directory", "blocked"))
        target = case / "result.wav"
        if action == "mix":
            if output == "blocked":
                old = case / "blocked"
                target = old / "result.wav"
            elif output == "directory":
                target.mkdir()
                old = target / "saved.wav"
            else:
                old = target
            if output != "absent":
                saved = identity(shutil.copyfile(reference, old))
            args = ["/pkg/utils/dawlab9-export", "-s", "48000", "-b", "float", "-o",
                    f"/case/{target.relative_to(case)}", "/case/Voice", snapshot]
            log = invoke(case, cmd, args, 0 if success else 1)
            require(("* Done." in log) == success, label, log)
            if not success and output != "blocked":
                require("Export failed or cancelled" in log, label, log)
            if success:
                pcm = session.d6.pcm(target, session.d6.FRAMES)
                if stock and kind == "missing":
                    require(hashlib.sha256(pcm).hexdigest() ==
                            "292efe0e01b8d767ade15c979d1df3a1fab1386d9c66468f73429ece33010cf7",
                            "Negative control did not install the dry mix", log)
                    require(identity(old) != saved, "Negative control did not replace the previous output")
                else:
                    session.equal(label, pcm, wet)
                    if not stock:
                        require(identity(target)[:2] != saved[:2], "Output was not replaced by rename")
            elif output == "absent":
                require(not target.exists() and not target.is_symlink(), label, log)
            else:
                require(identity(old) == saved, f"{label} changed the old file", log)
        else:
            # 17*8192 = 136*1024. With crash, job 137 is the very first
            # 1024-frame chunk of the latency drain, after all input was read.
            if not success:
                # A previous bounce with exactly this basename must survive.
                prior = root / "patch-bounce-direct-existing/Voice/interchange/Voice/audiofiles"
                for old in prior.glob("D8Probe%*.wav"):
                    shutil.copyfile(old, audio / old.name)
                protected = {p: identity(p) for p in audio.iterdir()}
                require(len(protected) == 3, label + " missing old take")
            frames = 139264 if kind == "crash" else session.d6.FRAMES
            log = invoke(case, cmd, ["/pkg/luasession", "/probe.lua", snapshot, str(frames)], 0)
            require(("D8 bounce ok" if success else "D8 bounce failed") in log and "D8 done" in log, label, log)
            if success:
                pcm = tuple(session.mono(audio / f"D8Probe%{ch}.wav") for ch in "LR")
                require(all(len(x) == frames * 4 and any(x) for x in pcm), label)
                require((pcm == dry) == (stock and kind == "missing"), label + " unexpected dry/wet PCM")
            else:
                require({p: identity(p) for p in audio.iterdir()} == protected, label + " changed existing media")
                require(not list((case / "Voice/peaks").rglob("*D8Probe*")), label + " left peaks")
        if not success:
            if output == "blocked":
                require("Cannot stage export" in log, label, log)
            elif output == "directory":
                require("Cannot publish completed export" in log, label, log)
            else:
                code = {"missing": 5, "crash": 2, "deadline": 3, "bad-id": 4, "lua": 1}[kind]
                reason = "code -1)" if kind == "lua" else (
                    f"code -{code}, block 1, frame 0)" if kind == "missing" else
                    f"code -{code}, block 137, frame {139264 if action == 'bounce' else 137216})")
                require(log.count("Offline processing failed in ") == 1 and reason in log, label, log)
        require(not list(case.rglob(".ardour-export-*")), label + " left a staging directory")
        require(identity(source) == original, label + " changed input")
        outcome = "wet" if success else "refused cleanly"
        if stock and kind == "missing":
            outcome = "reproduced dry overwrite" if action == "mix" else "reproduced dry region"
        print("PASS", label, outcome, flush=True)
        return pcm if success else None

    trial("mix", "direct", stock=True)
    trial("mix", "missing", stock=True)
    trial("mix", "direct")
    trial("mix", "isolated")
    for mode in ("missing", "crash", "deadline", "bad-id", "lua"):
        trial("mix", mode)
    trial("mix", "crash", output="absent")
    trial("mix", "direct", output="directory")
    trial("mix", "direct", output="blocked")
    trial("bounce", "missing", stock=True)
    direct = trial("bounce", "direct")
    isolated = trial("bounce", "isolated")
    require(direct == isolated, "Bounce PCM differs from direct ACE")
    print("PASS bounce L/R SHA-256", *(hashlib.sha256(x).hexdigest() for x in direct), flush=True)
    for mode in ("missing", "crash", "lua"):
        trial("bounce", mode)


def invoke(case, cmd, args, expected):
    result = subprocess.run([*cmd, *args], cwd=case, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30)
    log = result.stdout.decode(errors="replace")
    require(result.returncode == expected, f"{case.name}: exit {result.returncode} expected {expected}", log)
    return log


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, required=True, help="trusted integrated ArdourFork with local build")
    parser.add_argument("--box", type=Path, required=True, help="absolute pinned candidate-40")
    args = parser.parse_args()
    tree = args.tree.resolve(strict=True)
    box = args.box
    bootstrap.package(box)
    with tempfile.TemporaryDirectory(prefix="d6-core-", dir="/tmp") as name:
        work = Path(name)
        stage(work, tree)
        build(work, tree)
        root = work / "acceptance"
        peers = root / "peers"
        peers.mkdir(parents=True)
        index = bootstrap.install(root, box, {mode: peers / mode for mode in ("crash", "deadline", "bad-id")})
        session.exercise(root, box, index, peers, "ok")
        exercise(root, box, tree, work, index)
    print("PASS offline core acceptance including negative control")
