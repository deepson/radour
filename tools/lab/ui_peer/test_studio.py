#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the optional EQ10Q UI in a real DAW Lab using only private Xvfb and Dummy."""
import argparse
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import overlay as m


def isolate(tmp, kit, local, ui, mode, addon=None):
    lib = kit / "lib/ardour9"
    bank = m.base.package(kit)
    env = dict(HOME="/work/home", LANG="C.UTF-8", PATH="/xbin:/usr/bin", LV2_PATH="/empty",
               LD_LIBRARY_PATH="/host/lib/ardour9", SUIL_MODULE_DIR="/host/lib/ardour9",
               DAWLAB_LV2_SANDBOX="1", DAWLAB_EQ_TRACE="1", XDG_RUNTIME_DIR="/work/runtime",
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
           "--ro-bind", HERE.parent / "distribution/test_lv2_ui_host.py", "/fixture.py",
           "--ro-bind", kit / "start.sh", "/host/start.sh", "--ro-bind", tmp / "test_live", "/test_live",
           "--ro-bind", HERE / "studio.py", "/studio.py", "--ro-bind", tmp / "xcheck", "/xcheck"]
    for sub in ("etc/ardour9", "share/ardour9"):
        cmd += ["--ro-bind", kit / sub, "/host/" + sub]
    for tool in ("xvfb-run", "Xvfb"):
        cmd += ["--ro-bind", local / "testtools/usr/bin" / tool, "/xbin/" + tool]
    if mode != "plain":
        env["LV2_PATH"] = "/optional"
        cmd += ["--ro-bind", ui, "/optional"]
        if mode == "broken":
            cmd += ["--tmpfs", "/optional/" + m.BUNDLE + "/gui"]
    if addon and mode == "native":
        env["EQ_TEST_ADDON"] = "/Пробы EQ/дополнение"
        env["LV2_PATH"] = "/empty:/work/user-lv2"
        cmd += ["--ro-bind", addon, env["EQ_TEST_ADDON"], "--dir", "/work/user-lv2",
                "--ro-bind", kit / "share/dawlab/lv2.json", "/host/share/dawlab/lv2.json"]
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    cmd += ["--", "/xbin/xvfb-run", "-n", "235", "-s", "-screen 0 2200x1300x24 -nolisten tcp",
            "/usr/bin/python3", "-B", "/studio.py", mode]
    proc = sp.run(cmd, capture_output=True, text=True, errors="replace", timeout=70,
                  cwd=tmp, env=m.base.environment(tmp))
    if proc.returncode:
        raise RuntimeError(f"{mode}: {proc.stdout[-1400:]} {proc.stderr[-2600:]}")
    print("\n".join(line for line in proc.stdout.splitlines() if line.startswith("PASS ")), flush=True)


def check_rejection(tmp, kit, output):
    # Damage a second copy, never the supplied overlay.
    copy = tmp / "damaged"
    shutil.copytree(output, copy)
    dest = copy / "lv2" / m.BUNDLE

    def rejected():
        try:
            m.verify(kit, copy)
        except (OSError, RuntimeError):
            return
        raise RuntimeError("accepted damaged overlay")

    peer = dest / "eq10q-peer"
    peer.chmod(0o600)
    rejected()
    peer.chmod(0o700)
    m.verify(kit, copy)
    (dest / "eq10q-external.so").write_bytes(b"truncated")
    rejected()
    print("PASS opt-in guard: non-executable peer and truncated proxy rejected", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--local", type=Path, required=True)
    parser.add_argument("--addon", action="store_true", help="output is a complete start-eq10q package")
    args = parser.parse_args()
    kit = args.kit.resolve(strict=True)
    local = args.local.resolve(strict=True)
    output = args.output.resolve(strict=True)
    addon = output if args.addon else None
    if addon:
        output = addon / "overlay"
    ui = m.verify(kit, output)
    with tempfile.TemporaryDirectory(prefix="eq-studio-", dir="/tmp") as work:
        tmp = Path(work)
        check_rejection(tmp, kit, output)
        sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", HERE / "xcheck.cc",
                "-o", tmp / "xcheck", "-lX11", "-lXtst"], env=m.base.environment(tmp), check=True, timeout=30)
        m.controls(m.base.package(kit), tmp)
        sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-I", tmp,
                "-I", HERE.parents[2] / "gtk2_ardour", HERE / "test_live.cc", "-o", tmp / "test_live", "-ldl"],
               env=m.base.environment(tmp), check=True, timeout=30)
        for mode in ("native", "broken", "plain"):
            isolate(tmp, kit, local, ui, mode, addon)


if __name__ == "__main__":
    main()
