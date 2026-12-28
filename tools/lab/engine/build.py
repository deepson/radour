# SPDX-License-Identifier: GPL-3.0-or-later
"""Build only the Linux stdio host against an existing Waf build, without modifying it."""
import argparse
import ast
import json
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("out", type=Path, help="private output directory for the host and its lib/ links")
parser.add_argument("--tree", type=Path, default=HERE.parents[2], help="matching configured Ardour source tree")
parser.add_argument("--rust-analysis", type=Path, help="link the Radour sample observer against the matching libardour tree")
parser.add_argument("--installed", action="store_true", help="load Waf runtime relative to the installed engine")
parser.add_argument("--check-headers", action="store_true", help="preprocess the host with the Waf header paths")
parser.add_argument("--check-read-mask", action="store_true", help="compare audio playlist reads with native range subtraction")
parser.add_argument("--check-vst3-display", action="store_true", help="check the LSP VST3 meter and mesh protocol")
parser.add_argument("--check-native-ace", action="store_true", help="only build and check the isolated ACE worker against Waf")
parser.add_argument("--winhost-sources", type=Path, help="directory with the pinned VST host source archives")
parser.add_argument("--winhost-build", type=Path, help="private work directory for the Wine bridge")
parser.add_argument("--winhost-jobs", type=int, default=3)
args = parser.parse_args()
if args.winhost_build and not args.winhost_sources:
    parser.error("--winhost-build requires --winhost-sources")
root = args.tree.resolve(strict=True)
out = args.out.resolve()
build = root / "build"
libs = build / "libs"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

# Waf's ABI depends on the configured defines, including NDEBUG.
includes = []
# Match libltc_includes and libfluidsynth_includes exported by the Waf
# targets. Both live one level deeper than the other libardour headers.
internal = not any(d.split("=")[0] == "USE_EXTERNAL_LIBS" for d in cache["DEFINES"])
if internal:
    for folder, header in (("libltc/ltc", "ltc.h"), ("fluidsynth/fluidsynth", "fluidsynth.h")):
        path = root / "libs" / folder
        if not (path / header).is_file():
            parser.error(f"missing Waf dependency: {path / header}")
        includes.append(path)
for base in (root / "libs", libs):
    includes += [base]
    for folder in (base, base / "ctrl-interface"):
        includes.extend(p for p in folder.iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)

# The owner also pages region shapes and automation to the desktop.
# Unoptimized JSON templates dominate Stop on large sessions.
cmd = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-fno-fast-math", "-Wno-deprecated-declarations", "-pthread"]
cmd += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
if not args.installed:
    cmd.append("-DLAB_TREE=" + json.dumps(str(root), ensure_ascii=False))
cmd.append(HERE / "engine.cc")
if args.check_headers:
    # Resolve all transitive includes before starting the long desktop build.
    # -H lets us detect a system ltc.h silently masking the bundled header.
    probe = subprocess.run(cmd + ["-DRADOUR_RUST_ANALYSIS", "-E", "-H", "-o", os.devnull],
                           stderr=subprocess.PIPE, text=True)
    if probe.returncode:
        sys.stderr.write(probe.stderr[-3500:])
        raise SystemExit(probe.returncode)
    if internal and str(root / "libs/libltc/ltc/ltc.h") not in probe.stderr:
        parser.error("the host did not use Waf's bundled LTC header")
    print("PASS host headers match the configured Waf tree")
    raise SystemExit(0)

# The worker only needs LV2's C ABI. An installed worker resolves the same
# fixed bundle relative to itself, without a checkout fallback.
if not args.check_vst3_display and not args.check_read_mask:
    out.mkdir(parents=True, exist_ok=True)
    abi = cache["CXX"] + ["-std=c++17", "-O2"] + ["-I" + str(p) for p in cache.get("INCLUDES_LV2", [])]
    source = [] if args.installed else ["-DLAB_TREE=" + json.dumps(str(root), ensure_ascii=False)]
    subprocess.run(abi + source + [HERE / "native_worker.cc", "-o", out / "dawlab-native-worker", "-ldl"], check=True)
    subprocess.run(abi + ["-fPIC", "-shared", HERE / "native_lv2.cc", "-o", out / "dawlab-ace.so"], check=True)
    if args.check_native_ace:
        if args.installed:
            parser.error("--check-native-ace requires a development build")
        probe = out / "test-native-ace"
        subprocess.run(abi + [HERE / "test_native_ace.cc", "-o", probe, "-ldl"], check=True)
        subprocess.run([probe, libs / "LV2/a-reverb.lv2/a-reverb.so"], check=True, timeout=30)
        raise SystemExit(0)

# Uninstalled Waf builds may lack SONAME symlinks. Keep them private to this binary.
links = out / "lib"
links.mkdir(parents=True, exist_ok=True)
for path in libs.rglob("lib*.so"):
    dynamic = subprocess.check_output(["readelf", "-d", path], text=True, env=dict(os.environ, LC_ALL="C"))
    soname = re.search(r"SONAME.*?\[([^\]]+)\]", dynamic)
    link = links / (soname[1] if soname else path.name)
    if not link.exists():
        link.symlink_to(path.resolve())
    elif not link.samefile(path):
        parser.error(f"{link} belongs to another build, use a fresh directory")

if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
    # libardour provides the actual loader. Only the GTK lifecycle hooks are ours.
    cmd.append(HERE / "vst_lifecycle.cc")
cmd += ["-L" + str(libs / "midi++2"), "-lmidipp"]
for lib in ["ardour", "evoral", "temporal", "pbd"]:
    cmd += ["-L" + str(libs / lib), "-l" + lib]
cmd += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0", "sndfile", "fftw3f", "zlib"], text=True).split()
if any(d.startswith("VST3_SUPPORT") for d in cache["DEFINES"]):
    cmd.append("-lX11")
if args.rust_analysis and not (args.check_read_mask or args.check_vst3_display):
    cmd += ["-DRADOUR_RUST_ANALYSIS", args.rust_analysis.resolve(strict=True),
            "-Wl,--gc-sections", "-Wl,--exclude-libs,libradour_analysis.a", "-ldl", "-lm"]
cmd += ["-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib", "-Wl,-rpath-link," + str(links), "-o", out / "dawlab-engine"]
if args.check_read_mask or args.check_vst3_display:
    binary = out / ("test-vst3-display" if args.check_vst3_display else "test-read-mask")
    cmd[cmd.index(HERE / "engine.cc")] = HERE / ("test_vst3_display.cc" if args.check_vst3_display else "test_read_coverage.cc")
    cmd[-1] = binary
    subprocess.run(cmd, check=True, cwd=out)
    subprocess.run([binary], check=True, cwd=out)
    raise SystemExit(0)

subprocess.run(cmd, check=True, cwd=out)
print(out / "dawlab-engine")
subprocess.run(cache["CXX"] + ["-std=c++17", "-O2", HERE / "lv2_editor.cc",
               "-o", out / "dawlab-lv2-editor", "-lX11", "-ldl"], check=True)
if subprocess.run(["pkg-config", "--exists", "gtk+-2.0"]).returncode == 0:
    gtk = subprocess.check_output(["pkg-config", "--cflags", "--libs", "gtk+-2.0"], text=True).split()
    subprocess.run(cache["CXX"] + ["-std=c++17", "-O2", "-Wno-deprecated-declarations", "-DDAWLAB_GTK2",
                   HERE / "lv2_editor.cc", "-o", out / "dawlab-gtk2-editor", *gtk, "-lX11", "-ldl"], check=True)
else:
    print("GTK2 development files missing. Only external and X11 LV2 UI support built.")

# The matching DAW Lab Wine host is built with ../winhost/build.py.
for version in (2, 3):
    subprocess.run(cache["CXX"] + ["-std=c++17", "-O2", "-fPIC", "-shared", "-fno-gnu-unique",
                   f"-DHOST_VST{version}", HERE / "bridge_module.cc", "-o",
                   out / f"dawlab-host-vst{version}.so", "-ldl", "-pthread"], check=True)
damage = ["-DDAWLAB_XDAMAGE", "-lXdamage"] if subprocess.run(["pkg-config", "--exists", "xdamage"]).returncode == 0 else []
subprocess.run(cache["CXX"] + ["-std=c++17", "-O2", HERE / "editor_display.cc", *damage,
               "-o", out / "dawlab-editor-display", "-lX11", "-lXtst", "-lXcomposite"], check=True)

if args.winhost_sources:
    subprocess.run([sys.executable, "-B", HERE.parent / "winhost/build.py", args.winhost_sources,
                    args.winhost_build or out.parent / "build-winhost", "--jobs", str(args.winhost_jobs),
                    "--install", out], check=True)
