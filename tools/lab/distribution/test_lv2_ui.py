#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Probe the three distribution LV2 effects in clean, disposable X11 namespaces."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
# Bundle, plugin URI, gain symbol, value (~ +6 dB).
CASES = {
    "lsp": ("lsp-plugins.lv2", "http://lsp-plug.in/plugins/lv2/compressor_stereo", "g_out", "2"),
    "calf": ("calf.lv2", "http://calf.sourceforge.net/plugins/Compressor", "makeup", "2"),
    "eq10q": ("sapistaEQv2.lv2", "http://eq10q.sourceforge.net/eq/eq10qs", "output_gain", "6"),
}
UI = "http://lv2plug.in/ns/extensions/ui#"


def bundles(search):
    roots = [Path(p) for p in search.split(os.pathsep)]
    if not all(p.is_absolute() for p in roots):
        raise ValueError("--lv2-path needs absolute directories, no empty entries")
    result = {}
    for bundle, *_ in CASES.values():
        entry = next((p / bundle for p in roots if (p / bundle / "manifest.ttl").is_file()), None)
        if not entry:
            raise FileNotFoundError(f"{bundle}/manifest.ttl missing from --lv2-path")
        result[bundle] = entry.resolve(strict=True)
    return result


def build(work, lib, system_gtk=False):
    target = work / ("gtk-probe" if system_gtk else "ytk-probe")
    cmd = ["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-Wno-deprecated-declarations",
           "-DHAVE_LV2_1_18_6", "-Ilibs/ardour", "-Ilibs/tk/suil",
           str(HERE / "test_lv2_ui.cc"), "-o", str(target),
           "-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lsuil"]
    packages = ["lilv-0", "lv2", "pangocairo", "gobject-2.0", "x11", "xtst"]
    if system_gtk:
        cmd.append("-DSYSTEM_GTK")
        packages.append("gtk+-2.0")
    else:
        cmd += ["-Ilibs/tk/" + x for x in ("ytk", "ydk", "ydk-pixbuf", "ztk")]
        cmd += ["-lytk", "-lydk"]
    cmd += sp.check_output(["pkg-config", "--cflags", "--libs", *packages], text=True).split()
    sp.run(cmd, check=True, cwd=ROOT, env=dict(os.environ, TMPDIR=str(work)), timeout=90)
    return target


def isolate(binary, lib, bank, command, studio=None, *, bridge=True):
    env = {"HOME": "/work/home", "LANG": "C.UTF-8", "PATH": "/xbin:/usr/bin",
           "LV2_PATH": "/bank", "LD_LIBRARY_PATH": "/host/lib/ardour9",
           "SUIL_MODULE_DIR": "/host/lib/ardour9" if bridge else "/no-bridge",
           "DAWLAB_LV2_SANDBOX": "1", "XDG_RUNTIME_DIR": "/work/runtime",
           "GDK_BACKEND": "x11", "XDG_SESSION_TYPE": "x11", "NO_AT_BRIDGE": "1"}
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
           "--tmpfs", "/work", "--dir", "/work/home", "--perms", "0700", "--dir", "/work/runtime",
           "--chdir", "/work", "--ro-bind", binary, "/probe"]
    for folder in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(folder).exists():
            cmd += ["--ro-bind", folder, folder]
    # Catch absolute references to another installed bank in a staged package.
    if Path("/usr/lib/lv2").is_dir():
        cmd += ["--tmpfs", "/usr/lib/lv2"]
    if bank["calf.lv2"] != Path("/usr/lib/lv2/calf.lv2") and Path("/usr/lib/calf").is_dir():
        cmd += ["--tmpfs", "/usr/lib/calf"]
    for tool in ("xvfb-run", "Xvfb"):
        src = shutil.which(tool)
        if not src:
            raise RuntimeError(f"Missing {tool} in PATH")
        cmd += ["--ro-bind", src, "/xbin/" + tool]
    for bundle, path in bank.items():
        cmd += ["--ro-bind", path, "/bank/" + bundle]
    cmd += ["--ro-bind", lib, "/host/lib/ardour9"]
    if (lib / "LV2").is_dir():
        cmd += ["--tmpfs", "/host/lib/ardour9/LV2"]
    if studio:
        env.update(GTK_PATH="/host/etc/ardour9:/host/lib/ardour9",
                   ARDOUR_DLL_PATH="/host/lib/ardour9", ARDOUR_CONFIG_PATH="/host/etc/ardour9",
                   ARDOUR_DATA_PATH="/host/share/ardour9", ARDOUR_BACKEND_PATH="/host/lib/ardour9/backends",
                   ARDOUR_NO_PATCHFILES="1", VAMP_PATH="/host/lib/ardour9/vamp")
        for key in ("LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
            env[key] = "/empty"
        cmd += ["--dir", "/empty", "--ro-bind", HERE / "test_lv2_ui_host.py", "/host.py",
                "--tmpfs", "/host/lib/ardour9/backends",
                "--ro-bind", lib / "backends/libdummy_audiobackend.so",
                "/host/lib/ardour9/backends/libdummy_audiobackend.so"]
        for sub in ("etc/ardour9", "share/ardour9"):
            cmd += ["--ro-bind", studio / sub, "/host/" + sub]
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    cmd += ["xvfb-run", "-a", "-n", "235", "-s", "-screen 0 1920x1080x24 -nolisten tcp", *command]
    return sp.run(cmd, capture_output=True, text=True, errors="replace", timeout=70 if studio else 25)


def run_probe(binary, lib, bank, case, bridge=True):
    bundle, uri, gain, value = CASES[case]
    proc = isolate(binary, lib, bank, ["/probe", uri, gain, value], bridge=bridge)
    if not bridge:
        if (proc.returncode != 1 or "Failed to open module" not in proc.stderr
                or "suil\t2" not in proc.stdout or "editor\tmapped" in proc.stdout):
            raise RuntimeError("The missing-bridge control did not fail as expected\n" + proc.stdout + proc.stderr)
        print("PASS  LSP rejected with empty Suil module directory", flush=True)
        return
    print(case, proc.stdout, sep="\n", end="", flush=True)
    if proc.returncode:
        raise RuntimeError(f"{case} probe exited {proc.returncode}\n{proc.stderr}")
    rows = {line.split("\t")[0]: line.split("\t")[1:] for line in proc.stdout.splitlines()}
    if (rows["plugin"][0] != uri or not rows["plugin"][1].startswith("/bank/" + bundle + "/")
            or int(rows["dsp"][0]) < 1 or rows["dsp"][1] != gain):
        raise RuntimeError(f"wrong plugin or missing controls for {case}")
    editor = rows["editor"][0]
    if editor != "no-ui":
        request = rows["request"]
        if not request[2].startswith("/bank/" + bundle + "/"):
            raise RuntimeError("UI outside the expected bundle")
        if request[1] == UI + "GtkUI" and rows["suil"] != ["1"]:
            raise RuntimeError("expected native GtkUI rank")
        if case in ("lsp", "eq10q") and "ui-required\thttp://lv2plug.in/ns/ext/urid#map" not in proc.stdout:
            raise RuntimeError("expected UI requirement urid:map")
    if case == "lsp":
        if (editor == "no-ui" or rows["request"][1] != UI + "X11UI" or rows["suil"] != ["2"]
                or rows["inline"][:2] != ["1", "1"] or int(rows["inline"][2]) < 1
                or rows["editor"][:2] != ["mapped", "SuilX11Wrapper"]):
            raise RuntimeError("LSP X11, wrapper, draw or inline mismatch")
    if editor == "missing-binary" and "Unable to open UI library" not in proc.stderr:
        raise RuntimeError("missing Suil failure diagnostic")
    return editor


def external_fixture(work, bank):
    # Synthetic UI on a disposable copy. No vendor UI code or system bundle is changed.
    bundle = CASES["eq10q"][0]
    copy = work / bundle
    copy.mkdir()
    for name in ("eq10qs.ttl", "eq10qs.so"):
        src = bank[bundle] / name
        if not src.is_file() or src.is_symlink():
            raise ValueError(f"expected regular file {src}")
        shutil.copyfile(src, copy / name)
    (copy / "manifest.ttl").write_text(
        f"<{CASES['eq10q'][1]}> a <http://lv2plug.in/ns/lv2core#Plugin> .\n"
        f"<{CASES['eq10q'][1]}> <http://www.w3.org/2000/01/rdf-schema#seeAlso> <eq10qs.ttl> .\n")
    ttl = copy / "eq10qs.ttl"
    data = ttl.read_text()
    for before, after in (("http://eq10q.sourceforge.net/eq/eq10q/gui", "urn:dawlab:test:external"),
                          ("guiext:GtkUI", "guiext:external"), ("gui/eq10q_gui.so", "test-external.so")):
        if before not in data:
            raise RuntimeError(f"unrecognized EQ10Q test fixture: {before}")
        data = data.replace(before, after)
    ttl.write_text(data)
    common = ["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-Wno-deprecated-declarations",
              "-Igtk2_ardour", str(HERE / "test_lv2_ui_external.cc")]
    gtk = sp.check_output(["pkg-config", "--cflags", "--libs", "gtk+-2.0"], text=True).split()
    for file, flags in (("test-external.so", ["-shared", "-fPIC"]), ("test-gtk", ["-DGTK_WORKER", *gtk])):
        sp.run([*common, "-o", copy / file, *flags], check=True, cwd=ROOT, timeout=30,
               env=dict(os.environ, TMPDIR=str(work)))
    return {**bank, bundle: copy}


def run_host(binary, lib, bank, studio, modes, *, bridge=True):
    cmd = ["python3", "-B", "/host.py"]
    for case, mode in modes.items():
        cmd += [case, CASES[case][1], mode, CASES[case][0]]
    host = isolate(binary, lib, bank, cmd, studio, bridge=bridge)
    print(host.stdout, end="", flush=True)
    if host.returncode:
        raise RuntimeError(f"Dummy host ({modes}) exited {host.returncode}\n{host.stderr}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lv2-path", default="/usr/lib/lv2", help="absolute LV2 roots separated by ':'")
    parser.add_argument("--studio", type=Path, help="installed DAW Lab prefix, also exercise real Dummy windows")
    parser.add_argument("--require-ui", choices=CASES, action="append", default=[],
                        help="fail if this family has no working vendor editor (repeatable)")
    parser.add_argument("--check-fallback", action="store_true",
                        help="require Generic Controls after failed Suil loading and simulate a missing bridge")
    parser.add_argument("--check-external", action="store_true",
                        help="exercise a synthetic external GTK2 UI with the real EQ10Q DSP")
    args = parser.parse_args()
    if (args.check_fallback or args.check_external) and not args.studio:
        parser.error("window checks need --studio")
    bank = bundles(args.lv2_path)
    for name, path in bank.items():
        print(f"Bundle {name} -> {path}", flush=True)
    studio = args.studio.resolve() if args.studio else None
    lib = (studio or Path("/usr")) / "lib/ardour9"
    for soname in ("libsuil.so", "libytk.so", "libsuil_x11_in_gtk2.so"):
        if not (lib / soname).is_file():
            raise FileNotFoundError(lib / soname)
    with tempfile.TemporaryDirectory(prefix="lv2-ui-") as tmp:
        work = Path(tmp)
        binary = build(work, lib)
        gtk = None
        editors = {}
        for case in CASES:
            result = run_probe(binary, lib, bank, case)
            if result == "gtk2-process":
                gtk = gtk or build(work, lib, system_gtk=True)
                result = run_probe(gtk, lib, bank, case)
                if result != "mapped":
                    raise RuntimeError("GTK2 bridge check failed")
                result = "gtk2-helper"
            editors[case] = result
        run_probe(binary, lib, bank, "lsp", bridge=False)
        if studio:
            modes = editors.copy()
            if args.check_fallback:
                for case, mode in editors.items():
                    if mode == "missing-binary":
                        modes[case] = "require-generic"
            run_host(binary, lib, bank, studio, modes)
            if args.check_fallback:
                run_host(binary, lib, bank, studio, {"lsp": "missing-bridge"}, bridge=False)
            if args.check_external:
                fixture = external_fixture(work, bank)
                run_host(binary, lib, fixture, studio, {"eq10q": "external"})
                if args.check_fallback:
                    # Only the .so that we just compiled inside TemporaryDirectory.
                    (work / CASES["eq10q"][0] / "test-external.so").write_bytes(b"truncated")
                    run_host(binary, lib, fixture, studio, {"lsp": "mapped", "eq10q": "require-generic"})
        print("Vendor UI:", editors)
        missing = [k for k in args.require_ui if editors[k] not in ("mapped", "gtk2-helper")]
        if missing:
            raise RuntimeError("required vendor editors unavailable: " + ", ".join(missing))


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError, sp.SubprocessError) as err:
        sys.exit(str(err))
