# SPDX-License-Identifier: GPL-3.0-or-later
"""Build only the offline freeze component and run it against a local Waf build."""
import argparse
import ast
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", type=Path, default=Path("build"), help="Waf build directory")
    parser.add_argument("--demo-through", choices=["expander", "reverb", "eq"],
                        help="Instead of the suite, freeze the synthetic track through this ACE insert")
    parser.add_argument("--wav", type=Path, help="New stereo Float32 file for --demo-through")
    parser.add_argument("--sanitize", action="store_true", help="Clang ASan and UBSan for the local translation units")
    parser.add_argument("--linked", action="store_true", help="Use AudioTrackFreeze already linked into libardour")
    args = parser.parse_args()
    if bool(args.demo_through) != bool(args.wav):
        parser.error("--demo-through and --wav are used together")
    if args.wav and args.wav.exists():
        parser.error("Choose a new WAV path")
    root = Path(__file__).resolve().parents[2]
    build = args.build.resolve()
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    includes = [root, root / "libs/ardour/test"]
    for base in (root / "libs", build / "libs"):
        includes.append(base)
        for folder in (base, base / "ctrl-interface"):
            includes.extend(p for p in folder.iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    cmd = cache["CXX"] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    cmd += cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    cmd += ["-D" + d for d in cache["DEFINES"]]
    if args.sanitize:
        cmd = ["clang++"] + [v for v in cmd[1:] if v not in ("-fstrength-reduce", "-fshow-column")]
        cmd += ["-O0", "-fsanitize=address,undefined", "-fno-omit-frame-pointer"]
    if not args.linked:
        cmd.append("libs/ardour/audio_track_freeze.cc")
    cmd += ["tools/lab/test_audio_track_freeze.cc", "libs/ardour/test/test_ui.cc"]
    if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
        cmd.append("libs/ardour/test/dummy_lxvst.cc")
    for lib in ("ardour", "evoral", "temporal", "pbd"):
        cmd += ["-L" + str(build / "libs" / lib), "-l" + lib]
    cmd += subprocess.check_output(
        ["pkg-config", "--libs", "giomm-2.4", "libxml-2.0", "lilv-0", "sndfile"], text=True).split()
    with tempfile.TemporaryDirectory(prefix="audio-track-freeze-") as work:
        tmp = Path(work)
        (tmp / "empty").mkdir()
        libs = build / "libs"
        paths = {str(lib.parent) for lib in libs.rglob("lib*.so")}
        env = dict(PATH=os.environ["PATH"], LC_ALL="C", HOME=work, TMPDIR=work,
                   XDG_CONFIG_HOME=work, XDG_CACHE_HOME=work, XDG_DATA_HOME=work,
                   LD_LIBRARY_PATH=os.pathsep.join(sorted(paths)),
                   ARDOUR_NO_PATCHFILES="1",
                   ARDOUR_CONFIG_PATH=f"{root}:{build}:{build}/gtk2_ardour",
                   ARDOUR_DATA_PATH=f"{root}/share:{build}:{build}/gtk2_ardour",
                   ARDOUR_BACKEND_PATH=str(libs / "backends/dummy"),
                   ARDOUR_PANNER_PATH=str(libs / "panners"), LV2_PATH=str(tmp / "empty"),
                   LADSPA_PATH=work, VST_PATH=work, VST3_PATH=work)
        binary = tmp / "test_audio_track_freeze"
        subprocess.run(cmd + ["-o", binary], cwd=root, env=env, check=True)
        if args.sanitize:
            env.update(ASAN_OPTIONS="detect_leaks=0", UBSAN_OPTIONS="halt_on_error=1")
        for case in ([args.demo_through] if args.demo_through else ["mono", "stereo"]):
            folder = tmp / case
            folder.mkdir()
            (folder / ".freeze-fixture").touch()
            private = folder / "plugins"
            for name in ("a-comp.lv2", "a-exp.lv2", "a-eq.lv2", "a-reverb.lv2", "reasonablesynth.lv2"):
                shutil.copytree(libs / "LV2" / name, private / "LV2" / name)
            profile = dict(env, ARDOUR_DLL_PATH=str(private), HOME=str(folder),
                           XDG_CONFIG_HOME=str(folder), XDG_CACHE_HOME=str(folder), XDG_DATA_HOME=str(folder))
            subprocess.run([binary, folder, case], cwd=folder, env=profile, check=True, timeout=60)
            if args.wav:
                with (folder / "verified.wav").open("rb") as source, args.wav.open("xb") as target:
                    shutil.copyfileobj(source, target)


if __name__ == "__main__":
    main()
