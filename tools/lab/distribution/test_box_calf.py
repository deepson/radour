#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the portable LV2 payload, migrated Calf sessions and real plugin windows under bwrap."""
import argparse
import json
import os
from pathlib import Path
import resource
import shlex
import shutil
import subprocess as sp
import sys
import tempfile
import time

HERE = Path(__file__).resolve()
sys.path.insert(0, str(HERE.parent))
GUI = Path("/opt/Студия 45")
LIB = GUI / "lib/ardour9"
DRIVER = Path("/src/tools/lab/distribution")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def descriptors(box):
    """Check all additional DSP and UI entry points against Lilv in a private host."""
    import test_lv2_ui as ui
    with tempfile.TemporaryDirectory(prefix="box-descriptors-") as work:
        env = dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=work, TMPDIR=work)
        flags = sp.check_output(["pkg-config", "--cflags", "--libs", "lilv-0", "lv2"],
                                text=True, env=env, timeout=10)
        probe = Path(work) / "probe"
        sp.run(["g++", "-std=c++17", HERE.with_name("test_bundle_lv2.cc"), "-o", probe,
                *shlex.split(flags), "-ldl"], check=True, env=env, timeout=60)
        args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
                "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
                "--symlink", "usr/lib", "/lib64", "--proc", "/proc", "--dev", "/dev",
                "--tmpfs", "/tmp", "--chdir", "/tmp", "--ro-bind", probe, "/probe",
                "--setenv", "LV2_PATH", "/bank", "--setenv", "HOME", "/tmp", "--setenv", "OMP_NUM_THREADS", "1"]
        for path in ("/usr/lib/lv2", "/usr/lib/calf", "/usr/lib/lsp-plugins"):
            if Path(path).is_dir():
                args += ["--tmpfs", path]
        for bundle, *_ in ui.CASES.values():
            args += ["--ro-bind", box / "lib/ardour9/LV2" / bundle, "/bank/" + bundle]
        sp.run([*args, "--", "/probe", "267", "198", "--vinyl"], env=env, check=True, timeout=60)


def installed(box, legacy):
    import calf_resources as build
    import test_calf_resources as test
    import upgrade_calf as uc

    stock = legacy / uc.PREFIX
    require(build.sha(legacy / uc.LV2) == uc.BASE, "Wrong legacy fixture")
    original = json.loads((legacy / uc.LV2).read_bytes())
    original_files = {k.removeprefix(uc.PREFIX): v for k, v in original["files"].items()
                      if k.startswith(uc.PREFIX)}
    require(build.files(stock) == original_files, "Legacy bundle changed")
    recipe = box / uc.RECIPE / uc.REPORT
    require(build.sha(recipe) == uc.FIX, "Wrong packaged Calf recipe")
    fix = json.loads(recipe.read_bytes())
    live = build.files(box / build.BUNDLE)
    report = json.loads((box / uc.LV2).read_bytes())
    require(live == fix["files"] == {k.removeprefix(uc.PREFIX): v for k, v in report["files"].items()
                                     if k.startswith(uc.PREFIX)}, "Packaged Calf files changed")
    require(original_files == live | {"calf.so": original_files["calf.so"]}, "Bank or TTL changed")
    require(fix["plugins"] == original["bundles"][uc.CALF]["plugins"] == report["bundles"][uc.CALF]["plugins"],
            "Calf URI mismatch")
    # Use the packaged engine in both phases. Override only the legacy Calf
    # bundle for negative controls and saving the original absolute path.
    control = test.Candidate(box, stock)
    candidate = test.Candidate(control, box / build.BUNDLE)
    evidence = json.loads(test.HERE.with_name("test_calf_resources_evidence.json").read_bytes())
    require(live["calf.so"]["sha256"] == evidence["candidate"], "Unrecognized Calf DSP")
    with tempfile.TemporaryDirectory(prefix="box-calf-") as directory:
        tmp = Path(directory)
        test.descriptors(tmp, candidate, fix["plugins"])
        probe = test.host.compile_probe(tmp)
        require(test.vinyl(tmp, candidate, probe) == evidence["vinyl"], "Vinyl signal changed")
        require(test.instruments(tmp, candidate, probe) == evidence["pcm_sha256"], "SF2 signal changed")
        print("PASS 52 Calf instances, 7 Vinyl layers, 7 Fluidsynth renders, masked controls", flush=True)
        for key in ("new_session", "legacy_session"):
            result = test.session(tmp, candidate, key == "legacy_session")
            require(result["soundfont"] == evidence[key]["soundfont"], "Wrong saved SoundFont")
            require(all(abs(v - e) < 0.1 for name, pair in result["dbfs"].items()
                        for v, e in zip(pair, evidence[key]["dbfs"][name])), "Unexpected session signal")
            print("PASS", key, result, flush=True)


def inside():
    require(HERE == DRIVER / "test_box_calf.py" and Path.cwd() == Path("/work")
            and os.getenv("DAWLAB_LV2_SANDBOX") == "1" and os.getenv("DISPLAY", "").startswith(":"),
            "Requires private bwrap/Xvfb")
    import test_lv2_ui as ui
    import test_lv2_ui_host as host

    host.LIB = LIB
    require(not list(Path("/usr/share/calf").glob("*")), "Exposed system Calf data")
    require(not list(Path("/usr/lib/lv2").glob("*")), "Exposed system LV2 bank")
    cases = [(key, uri, "mapped" if key == "lsp" else "no-ui", bundle)
             for key, (bundle, uri, *_) in ui.CASES.items()]
    requests = host.make_session(cases)
    log = Path("/work/editor.log")
    with log.open("wb") as stream:
        app = sp.Popen([GUI / "start.sh", "-a", "-n", "-P", "-c", "lv2-probe", host.SESSION],
                       stdout=stream, stderr=stream)
        try:
            expected = ["LV2/calf.lv2/calf.so", "LV2/sapistaEQv2.lv2/eq10qs.so",
                        "LV2/lsp-plugins.lv2/lsp-plugins-lv2.so", "LV2/lsp-plugins.lv2/lsp-plugins-lv2ui.so",
                        "backends/libdummy_audiobackend.so", "libsuil_x11_in_gtk2.so"]
            for _ in range(150):
                require(app.poll() is None, "Studio exited before loading effects")
                maps = Path(f"/proc/{app.pid}/maps").read_text()
                if all(str(LIB / name) in maps for name in expected):
                    break
                time.sleep(.1)
            else:
                raise RuntimeError(f"Unmapped package modules: {[n for n in expected if str(LIB / n) not in maps]}")
            host.check(app, log, cases, requests)
        except Exception:
            print(log.read_text(errors="replace")[-2000:], file=sys.stderr)
            raise
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=5)


def gui(box):
    import test_lv2_ui as ui
    env = dict(HOME="/work/home", LC_ALL="C.UTF-8", PATH="/xbin:/usr/bin", XDG_RUNTIME_DIR="/work/runtime",
               ARDOUR_DLL_PATH=LIB, ARDOUR_CONFIG_PATH=GUI / "etc/ardour9", ARDOUR_DATA_PATH=GUI / "share/ardour9",
               LD_LIBRARY_PATH=LIB, LV2_PATH="/empty", ARDOUR_BACKEND_PATH=LIB / "backends",
               DAWLAB_LV2_SANDBOX="1", GDK_BACKEND="x11", NO_AT_BRIDGE="1", XDG_SESSION_TYPE="x11",
               DAWLAB_DISABLE_EXTERNAL_UI="1",
               OMP_NUM_THREADS="1")
    for kind in ("LADSPA", "LXVST", "VST", "VST3", "CLAP"):
        env[kind + "_PATH"] = "/empty"
    with tempfile.TemporaryDirectory(prefix="box-ui-") as work:
        probe = ui.build(Path(work), box / "lib/ardour9")
        args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
                "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
                "--tmpfs", "/work", "--dir", "/work/home", "--perms", "0700", "--dir", "/work/runtime",
                "--dir", "/empty", "--chdir", "/work", "--ro-bind", probe, "/probe",
                "--ro-bind", box, GUI, "--tmpfs", GUI / "runtime", "--tmpfs", LIB / "backends",
                "--ro-bind", box / "lib/ardour9/backends/libdummy_audiobackend.so",
                LIB / "backends/libdummy_audiobackend.so"]
        args += ["--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64"]
        for path in ("/usr", "/etc/fonts"):
            args += ["--ro-bind", path, path]
        for path in ("/usr/share/calf", "/usr/share/ardour9", "/usr/share/lv2", "/usr/lib/lv2",
                     "/usr/lib/calf", "/usr/lib/ardour9", "/usr/lib/vst", "/usr/lib/vst3", "/usr/lib/ladspa"):
            if Path(path).is_dir():
                args += ["--tmpfs", path]
        for name in (HERE.name, "test_lv2_ui.py", "test_lv2_ui_host.py"):
            args += ["--ro-bind", HERE.with_name(name), DRIVER / name]
        for tool in ("xvfb-run", "Xvfb"):
            require(shutil.which(tool), f"Missing {tool}")
            args += ["--ro-bind", shutil.which(tool), "/xbin/" + tool]
        for key, value in env.items():
            args += ["--setenv", key, value]
        args += ["--", "xvfb-run", "-a", "-n", "235", "-s", "-screen 0 1920x1080x24 -nolisten tcp",
                 "python3", "-IB", DRIVER / HERE.name, "--inside"]
        sp.run(args, stdin=sp.DEVNULL, env=dict(PATH="/usr/bin:/bin"), check=True, timeout=90)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path)
    parser.add_argument("--legacy-lv2", type=Path, required=True, help="original extended LV2 staging directory")
    args = parser.parse_args()
    import test_plugin_ui
    import test_lv2_in_studio
    box = args.box.resolve(strict=True)
    test_plugin_ui.check_package(box)
    descriptors(box)
    if (box / "share/dawlab/editors").exists():
        # ExternalUI windows have their own process. Verify the default path
        # and two-way edits before checking the in-process generic fallback.
        external = HERE.parent.parent / "ui_peer/test_bundled.py"
        sp.run([sys.executable, "-IB", external, box, "--xbin", Path(shutil.which("Xvfb")).parent],
               check=True, timeout=180)
    gui(box)
    test_lv2_in_studio.exercise_studio(box)
    installed(box, args.legacy_lv2.resolve(strict=True))


if __name__ == "__main__":
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if sys.argv[1:] == ["--inside"]:
        inside()
    else:
        main()
