#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the optional Calf Compressor or Deesser UI in a real DAW Lab using only private Xvfb and Dummy."""
import argparse
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build as m


def isolate(tmp, kit, local, ui, mode, model):
    lib = kit / "lib/ardour9"
    bank = m.package(kit, model)
    env = dict(HOME="/work/home", LANG="C.UTF-8", PATH="/xbin:/usr/bin", LV2_PATH="/empty",
               LD_LIBRARY_PATH="/host/lib/ardour9", SUIL_MODULE_DIR="/host/lib/ardour9",
               DAWLAB_LV2_SANDBOX="1", DAWLAB_CALF_TRACE="1", XDG_RUNTIME_DIR="/work/runtime",
               GDK_BACKEND="x11", XDG_SESSION_TYPE="x11", NO_AT_BRIDGE="1",
               GTK_PATH="/host/etc/ardour9:/host/lib/ardour9",
               ARDOUR_DLL_PATH="/host/lib/ardour9", ARDOUR_CONFIG_PATH="/host/etc/ardour9",
               ARDOUR_DATA_PATH="/host/share/ardour9", ARDOUR_BACKEND_PATH="/host/lib/ardour9/backends",
               ARDOUR_NO_PATCHFILES="1", VAMP_PATH="/host/lib/ardour9/vamp")
    for key in ("LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        env[key] = "/empty"
    cmd = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
           "--ro-bind", "/usr", "/usr", "--tmpfs", "/usr/lib/lv2",
           "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
           "--ro-bind", "/etc/fonts", "/etc/fonts", "--proc", "/proc", "--dev", "/dev",
           "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/work", "--dir", "/work/home",
           "--perms", "0700", "--dir", "/work/runtime", "--chdir", "/work", "--dir", "/empty",
           "--ro-bind", lib, "/host/lib/ardour9", "--tmpfs", "/host/lib/ardour9/LV2",
           "--ro-bind", bank, "/host/lib/ardour9/LV2/" + bank.name, "--tmpfs", "/host/lib/ardour9/backends",
           "--ro-bind", lib / "backends/libdummy_audiobackend.so", "/host/lib/ardour9/backends/libdummy_audiobackend.so",
           "--ro-bind", HERE.parents[1] / "distribution/test_lv2_ui_host.py", "/fixture.py",
           "--ro-bind", kit / "start.sh", "/host/start.sh", "--ro-bind", tmp / "scroll", "/scroll",
           "--ro-bind", tmp / "signal", "/signal",
           "--ro-bind", HERE / "studio.py", "/studio.py", "--ro-bind", tmp / "xcheck", "/xcheck"]
    for installed in ("/usr/share/calf", "/usr/lib/calf"):
        if Path(installed).is_dir():
            cmd += ["--tmpfs", installed]
    for sub in ("etc/ardour9", "share/ardour9"):
        cmd += ["--ro-bind", kit / sub, "/host/" + sub]
    for tool in ("xvfb-run", "Xvfb"):
        cmd += ["--ro-bind", local / "testtools/usr/bin" / tool, "/xbin/" + tool]
    env["DAWLAB_TEST_MODEL"] = model.slug
    if model == m.DEESSER:
        for sub in ("share/dawlab/editors", "lib/ardour9/LV2/sapistaEQv2.lv2"):
            cmd += ["--ro-bind", kit / sub, "/host/" + sub]
    bundled = kit / "share/dawlab/editors/deesser/lv2"
    if model == m.DEESSER and bundled.is_dir():
        m.require(ui == bundled, "Use the packaged Deesser directory")
        # No LV2_PATH entry for the packaged UI. The auxiliary direct DSP/UI
        # test uses /optional independently of the Studio discovery path.
        inner = "/host/share/dawlab/editors/deesser/lv2"
        if mode == "plain":
            cmd += ["--tmpfs", inner]
        else:
            env["DAWLAB_TEST_BUNDLED"] = "1"
            cmd += ["--symlink", inner, "/optional"]
            if mode == "broken":
                cmd += ["--tmpfs", inner + "/" + model.bundle + "/share"]
    elif mode != "plain":
        env["LV2_PATH"] = "/optional"
        cmd += ["--ro-bind", ui, "/optional"]
        if mode == "broken":
            cmd += ["--tmpfs", "/optional/" + model.bundle + "/share"]
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    cmd += ["--", "/xbin/xvfb-run", "-n", "235", "-s", "-screen 0 2200x1300x24 -nolisten tcp",
            "/usr/bin/python3", "-B", "/studio.py", mode]
    proc = sp.run(cmd, capture_output=True, text=True, errors="replace", timeout=70,
                  cwd=tmp, env=m.environment(tmp))
    if proc.returncode:
        raise RuntimeError(f"{mode}: {proc.stdout[-1400:]} {proc.stderr[-2600:]}")
    print("\n".join(line for line in proc.stdout.splitlines() if line.startswith("PASS ")), flush=True)


def check_rejection(tmp, kit, output, model):
    # Damage a second copy, never the supplied overlay.
    copy = tmp / "damaged"
    shutil.copytree(output, copy)
    dest = copy / "lv2" / model.bundle

    def rejected():
        try:
            m.verify(kit, copy, model)
        except (OSError, RuntimeError):
            return
        raise RuntimeError("accepted damaged overlay")

    other = m.COMPRESSOR if model == m.DEESSER else m.DEESSER
    try:
        m.verify(kit, copy, other)
    except RuntimeError:
        pass
    else:
        raise RuntimeError("accepted wrong model")

    peer = dest / f"{model.slug}-peer"
    peer.chmod(0o600)
    rejected()
    peer.chmod(0o700)
    m.verify(kit, copy, model)
    (dest / f"{model.slug}-ui.so").write_bytes(b"truncated")
    rejected()
    print("PASS opt-in guard: wrong model, non-executable peer and truncated proxy rejected", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--local", type=Path, required=True)
    parser.add_argument("--deesser", action="store_true")
    args = parser.parse_args()
    model = m.DEESSER if args.deesser else m.COMPRESSOR
    kit = args.kit.resolve(strict=True)
    local = args.local.resolve(strict=True)
    output = args.output.resolve(strict=True)
    ui = m.verify(kit, output, model)
    with tempfile.TemporaryDirectory(prefix="calf-studio-", dir="/tmp") as work:
        tmp = Path(work)
        check_rejection(tmp, kit, output, model)
        for name, src in (("xcheck", HERE.parent / "xcheck.cc"), ("scroll", HERE / "scroll.cc")):
            sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", *model.flags, src,
                    "-o", tmp / name, "-lX11", "-lXtst"], env=m.environment(tmp), check=True, timeout=30)
        sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", *model.flags,
                "-I", HERE.parents[3] / "gtk2_ardour", HERE / "test_signal.cc",
                "-o", tmp / "signal", "-ldl"], env=m.environment(tmp), check=True, timeout=30)
        for mode in ("native", "broken", "plain"):
            isolate(tmp, kit, local, ui, mode, model)


if __name__ == "__main__":
    main()
