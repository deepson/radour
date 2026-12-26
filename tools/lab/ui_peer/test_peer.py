#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a real EQ10Q GtkUI in a temporary directory, exercise only in bwrap/Xvfb."""
import argparse
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
SOURCE = "828a347c56edb72bb6cc9234785f4a41b3e644ebf86baa0fc85c94462d365e7c"
GTKMM = {
    "libgdkmm-2.4.so.1": "bce3611e80e4a6242b5e4a8ca5832b0bcbb63b7afdc993a2e903342e02f5f5d8",
    "libgtkmm-2.4.so.1": "6c69d68111ecfa42493d3f466e13c3b82b67409a8bfe4c94a32d42741105a240",
}
BUNDLE = "sapistaEQv2.lv2"


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def environment(tmp):
    return dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=str(tmp), TMPDIR=str(tmp))


def build_ui(tmp, archive, local):
    require(sha(archive) == SOURCE, "Unexpected EQ10Q source archive")
    with tarfile.open(archive, "r:gz") as tf:
        tf.extractall(tmp, filter="data")
    src = tmp / "eq10q-eq10q"
    prefix = local / "gtkmm/usr"
    libs = prefix / "lib/x86_64-linux-gnu"
    pc = tmp / "pc"
    pc.mkdir()
    for name in GTKMM:
        require(sha(libs / name) == GTKMM[name], f"Unexpected {name}")
    # Rebase the two .pc files in our temporary tree. Never edit the SDK.
    for name in ("gtkmm-2.4.pc", "gdkmm-2.4.pc"):
        text = (libs / "pkgconfig" / name).read_text()
        require(text.startswith("prefix="), "Unexpected pkg-config file")
        (pc / name).write_text("prefix=" + str(prefix) + "\n" + text.split("\n", 1)[1])
    env = dict(environment(tmp), PKG_CONFIG_PATH=str(pc))
    build = tmp / "build"
    commands = [
        ["pkg-config", "--exists", "gtkmm-2.4", "lv2"],
        ["cmake", "-S", src, "-B", build, "-G", "Ninja", "-DCMAKE_BUILD_WITH_INSTALL_RPATH=ON",
         "-DCMAKE_INSTALL_RPATH=$ORIGIN/private", "-DCMAKE_SHARED_LINKER_FLAGS=-Wl,--disable-new-dtags",
         f"-DCMAKE_CXX_FLAGS_RELEASE=-O1 -ffile-prefix-map={tmp}=.", "-DCMAKE_BUILD_TYPE=Release"],
        ["cmake", "--build", build, "--parallel", "1", "--target", "eq10q_gui", "copy_gui_assets"],
    ]
    for cmd in commands:
        p = sp.run(cmd, cwd=tmp, env=env, stdout=sp.PIPE, stderr=sp.STDOUT, text=True, timeout=180)
        require(p.returncode == 0, f"{cmd[0]} failed: {p.stdout[-1800:]}")
    gui = src / "bin/EQ10QPlugins.lv2/gui"
    (gui / "private").mkdir()
    for name in GTKMM:
        shutil.copyfile(libs / name, gui / "private" / name)
    elf = sp.check_output(["readelf", "-d", gui / "eq10q_gui.so"], env=env, text=True)
    require("[$ORIGIN/private]" in elf and "(RPATH)" in elf, "Unexpected UI rpath")
    return gui

def compile_pair(tmp):
    env = environment(tmp)
    for name, pkg in (("peer", "gtk+-2.0"), ("host", "lilv-0"), ("test_protocol", "lv2")):
        flags = sp.check_output(["pkg-config", "--cflags", "--libs", pkg, "lv2"], env=env, text=True)
        sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-Wno-deprecated-declarations",
                HERE / (name + ".cc"), "-o", tmp / name, *shlex.split(flags), "-ldl"],
               check=True, timeout=60, env=env)
    sp.run(["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--chdir", "/",
            "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
            "--symlink", "usr/lib", "/lib64", "--ro-bind", tmp / "test_protocol", "/test", "--", "/test"],
           cwd=tmp, check=True, timeout=5, env=env)


def sandbox(tmp, local, bank, gui, mode):
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr", "/usr", "--tmpfs", "/usr/lib/lv2",
            "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
            "--ro-bind", "/etc/fonts", "/etc/fonts", "--proc", "/proc", "--dev", "/dev",
            "--tmpfs", "/tmp", "--tmpfs", "/run", "--dir", "/run/eq-test", "--dir", "/tmp/home",
            "--perms", "0700", "--dir", "/tmp/runtime", "--chdir", "/tmp/home",
            "--ro-bind", bank, "/bank/" + BUNDLE, "--ro-bind", tmp / "host", "/host",
            "--ro-bind", tmp / "peer", "/peer"]
    for tool in ("Xvfb", "xvfb-run"):
        args += ["--ro-bind", local / "testtools/usr/bin" / tool, "/xbin/" + tool]
    if mode != "missing":
        args += ["--ro-bind", gui, "/editor/gui"]
        if mode == "dependency":
            args += ["--tmpfs", "/editor/gui/private"]
    env = dict(PATH="/xbin:/usr/bin", LC_ALL="C.UTF-8", HOME="/tmp/home", XDG_RUNTIME_DIR="/tmp/runtime",
               LV2_PATH="/bank", DAWLAB_EQ_PEER_TEST="1", GDK_BACKEND="x11", NO_AT_BRIDGE="1")
    for key, value in env.items():
        args += ["--setenv", key, value]
    args += ["--", "/xbin/xvfb-run", "-n", "235", "-s", "-screen 0 1600x1000x24 -nolisten tcp", "/host", mode]
    p = sp.run(args, env=environment(tmp), stdin=sp.DEVNULL, capture_output=True, timeout=25,
               text=True, errors="replace")
    require(p.returncode == 0, f"{mode}: {p.returncode}\n{p.stdout[-500:]}\n{p.stderr[-1400:]}")
    return p

def package(kit):
    data = json.loads((kit / "share/dawlab/lv2.json").read_text())
    bank = kit / "lib/ardour9/LV2" / BUNDLE
    require(bank.is_dir() and bank.resolve() == bank, "Missing package bundle")
    require(not data["bundles"][BUNDLE]["interfaces"] and not (bank / "gui").exists(), "Expected DSP-only kit")
    for name in ("eq10qs.so", "eq10qs.ttl", "manifest.ttl"):
        f = bank / name
        require(f.is_file() and not f.is_symlink() and sha(f) == data["files"][f"lib/lv2/{BUNDLE}/{name}"]["sha256"],
                f"Invalid package file: {name}")
    require(sha(bank / "eq10qs.so") == "0b95e4b93cd6d00ade3de926cfc1b4c6a5fb865976385e4382610b3f33c6e8b5",
            "Different EQ10Q Stereo DSP")
    return bank


def check(kit, local, archive):
    bank = package(kit)
    cases = {"missing": ("generic", "load", "eq10q_gui.so")}
    results = {}
    report = dict(schema=1, dsp=sha(bank / "eq10qs.so"), cases=results)
    with tempfile.TemporaryDirectory(prefix="eq-peer-", dir="/tmp") as work:
        tmp = Path(work)
        compile_pair(tmp)
        gui = None
        if archive:
            gui = build_ui(tmp, archive, local)
            cases.update(native=("native", "none", ""), dependency=("generic", "load", "libgtkmm-2.4.so.1"),
                         drop=("generic", "exit", ""))
            report.update(source=SOURCE, gtkmm=GTKMM, ui=sha(gui / "eq10q_gui.so"))
        for mode, (editor, reason, error) in cases.items():
            run = sandbox(tmp, local, bank, gui, mode)
            line, = [s for s in run.stdout.splitlines() if s.startswith("RESULT ")]
            _, name, actual, why, low, high = line.split()
            require((name, actual, why) == (mode, editor, reason) and error in run.stderr,
                    f"{line}\n{run.stderr[-800:]}")
            require(abs(float(low) + 6) < 0.06 and abs(float(high) - 3) < 0.06, "Wrong DSP output")
            results[mode] = dict(editor=editor, reason=reason, measured_db=[float(low), float(high)])
            if editor == "generic":
                results[mode]["generic_controls"] = 54
            if mode in ("native", "drop"):
                results[mode].update(rate=48000, fft_bins=2049, peak_hz=750)
            if mode == "drop":
                results[mode]["retained_db"] = -6
    require(package(kit) == bank, "Package changed")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    parser.add_argument("--local", required=True, type=Path, help="Local eq/ with testtools/ and gtkmm/")
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--source", type=Path, help="Local eq10q-ui-source.tar.gz")
    choice.add_argument("--generic-only", action="store_true", help="Run the missing UI path without gtkmm")
    args = parser.parse_args()
    data = check(args.kit.resolve(strict=True), args.local.resolve(strict=True), args.source)
    print(json.dumps(data, sort_keys=True, indent=2, allow_nan=False))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, tarfile.TarError, sp.SubprocessError) as error:
        print(f"Ошибка проверки EQ10Q: {error}", file=sys.stderr)
        sys.exit(2)
