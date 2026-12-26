#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a relocatable Calf Compressor or Deesser ExternalUI from a local 0.90.9 archive."""
import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ARCHIVE = "2d304eed88e87438b2b8857a2f4480046bf4003bce2e17a042abdbbf7d59122f"
DSPS = {"af3eb26e3f4eb4d9f99136d7116ace4df3174a76ced3f2e269568f09965539d7",
        "2f427deeb979aa70825e0ae75693eb444d41a6fff7862433fa157389aed6bec3"}
TTL = "fca2e638c8bc86c5a5a90bfa2dea31aff2d1734aabfe35f7d47129192a747d3d"
MANIFEST = "fad039b9e3aa592487c8b2186f4ab1a2443f2db8d92c0f9397d73ba4f84bb528"


@dataclass(frozen=True)
class Model:
    name: str
    ttl: str
    directory: Path

    @property
    def slug(self):
        return self.name.lower()

    @property
    def bundle(self):
        return f"dawlab-{self.slug}-ui.lv2"

    @property
    def uri(self):
        return "http://calf.sourceforge.net/plugins/" + self.name

    @property
    def flags(self):
        return ["-DDAWLAB_CALF_DEESSER"] if self.name == "Deesser" else []


COMPRESSOR = Model("Compressor", TTL, HERE)
# Keep existing Compressor imports and default CLI intact.
BUNDLE, URI = COMPRESSOR.bundle, COMPRESSOR.uri
DEESSER = Model("Deesser", "a7aae7b6ec3d9ea818f16ea9dde5fcbdf3cf842379856a5c1b9422ffeaffb1b1", HERE / "deesser")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def sha(path):
    require(path.is_file() and not path.is_symlink(), f"Not a regular file: {path}")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def environment(tmp):
    return dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=str(tmp), TMPDIR=str(tmp))


def package(kit, model=COMPRESSOR):
    data = json.loads((kit / "share/dawlab/lv2.json").read_text())
    bank = kit / "lib/ardour9/LV2/calf.lv2"
    require(bank.resolve() == bank and not data["bundles"]["calf.lv2"]["interfaces"], "Expected DSP-only Calf")
    for name in ("calf.so", f"{model.name}.ttl", "manifest.ttl"):
        digest = sha(bank / name)
        require(digest == data["files"]["lib/lv2/calf.lv2/" + name]["sha256"], f"Changed {name}")
    require(sha(bank / "calf.so") in DSPS and sha(bank / f"{model.name}.ttl") == model.ttl and
            sha(bank / "manifest.ttl") == MANIFEST, "Unknown Calf build or layout")
    return bank


def prepare(src, here, model=COMPRESSOR):
    shutil.copyfile(here / "CMakeLists.txt", src / "CMakeLists.txt")
    # The supported models use only scalar controls. Never enable the Calf Atom
    # configure protocol or pass pointers into the other process.
    p = src / "src/lv2gui.cpp"
    text = p.read_text().replace("uint32_t property_type, string_type, event_transfer;",
                                 "uint32_t property_type = 0, string_type = 0, event_transfer = 0;")
    # The stock XML gates its line graph on direct access to an in-process
    # DSP instance. Give the same widget a read-only control-backed source.
    shutil.copyfile(model.directory / "curve.h", src / "src/curve.h")
    for before, after in (
        ("#include <glib.h>", '#include <glib.h>\n#include "curve.h"'),
        ("    static int argc = 0;", f'    if (!plugin_uri || strcmp(plugin_uri, "{model.uri}")) return NULL;\n'
                                     "    static int argc = 0;"),
        ("    int source_id;", f"    int source_id;\n    {model.slug}_curve plot {{params}};"),
        ("return plugin_proxy_base::get_line_graph_iface();", "return &plot;"),
    ):
        require(text.count(before) == 1, f"Unexpected GUI source: {before}")
        text = text.replace(before, after)
    p.write_text("".join(line for line in text.splitlines(True) if "CALF DEBUG:" not in line))


def assemble(tmp, src, kit, gui, stage, model=COMPRESSOR):
    bank = package(kit, model)
    env = environment(tmp)
    dest = stage / "lv2" / model.bundle
    dest.mkdir(parents=True)
    flags = ["g++", *model.flags, "-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror", "-fvisibility=hidden",
             "-Wno-deprecated-declarations", "-I", HERE.parents[3] / "gtk2_ardour", "-Wl,-z,now,-z,relro,-z,defs"]
    gtk = sp.check_output(["pkg-config", "--cflags", "--libs", "gtk+-2.0", "lv2"], env=env, text=True)
    sp.run([*flags, "-shared", "-fPIC", HERE / "external.cc", "-o", dest / f"{model.slug}-ui.so", "-ldl"],
           cwd=tmp, env=env, check=True, timeout=60)
    sp.run([*flags, HERE / "peer.cc", "-o", dest / f"{model.slug}-peer", *shlex.split(gtk), "-ldl"],
           cwd=tmp, env=env, check=True, timeout=60)
    shutil.copyfile(model.directory / "manifest.ttl", dest / "manifest.ttl")
    shutil.copyfile(gui, dest / "libcalflv2gui.so")
    assets = dest / "share/calf"
    (assets / "gui").mkdir(parents=True)
    xml = src / f"gui/gui/{model.slug}.xml"
    require(sha(xml) == sha(bank / f"resources/gui/{model.slug}.xml"), "Wrong XML")
    layout = xml.read_text()
    require(layout.count('cond="directlink"') == 1, "Unexpected graph layout")
    (assets / f"gui/{model.slug}.xml").write_text(layout.replace('cond="directlink"', 'cond="lv2gui"'))
    theme = Path("styles/Calf_Default")
    (assets / theme).mkdir(parents=True)
    for png in (src / "gui" / theme).glob("*.png"):
        require(sha(png) == sha(bank / "resources" / theme / png.name), f"Wrong image: {png.name}")
        shutil.copyfile(png, assets / theme / png.name)
    rc = (src / "gui" / theme / "gtk.rc.in").read_text()
    (assets / theme / "gtk.rc").write_text(rc.replace("@guidatadir@", "/proc/self/cwd/share/calf/" + str(theme)))
    for name in ("AUTHORS", "COPYING", "COPYING.ASSETS", "COPYING.GPL"):
        shutil.copyfile(src / name, stage / name)
    info = dict(schema=1, plugin=model.uri, source=ARCHIVE, ttl=model.ttl, files=inventory(stage))
    (stage / "overlay.json").write_text(json.dumps(info, sort_keys=True, indent=2) + "\n")


def build(kit, archive, output, model=COMPRESSOR):
    require(not output.exists() and not output.is_symlink() and not output.resolve().is_relative_to(kit),
            "Use a new directory outside the package")
    package(kit, model)
    require(sha(archive) == ARCHIVE, "Unexpected Calf source")
    with tempfile.TemporaryDirectory(prefix=f"calf-{model.slug}-", dir="/tmp") as work:
        tmp = Path(work)
        with tarfile.open(archive, "r:gz") as tf:
            tf.extractall(tmp, filter="data")
        src = tmp / "calf-0.90.9"
        prepare(src, HERE, model)
        folder = tmp / "build"
        for cmd in (["cmake", "-S", src, "-B", folder, "-G", "Ninja"],
                    ["cmake", "--build", folder, "--parallel", "1", "--target", "calflv2gui"]):
            result = sp.run(cmd, cwd=tmp, env=environment(tmp), stdout=sp.PIPE, stderr=sp.STDOUT,
                            text=True, timeout=240)
            require(result.returncode == 0, result.stdout[-2400:])
        stage = tmp / "overlay"
        assemble(tmp, src, kit, folder / "libcalflv2gui.so", stage, model)
        shutil.copytree(stage, output)


def inventory(root):
    files = {}
    for f in sorted(root.rglob("*")):
        require(not f.is_symlink(), f"Unexpected link: {f}")
        if not f.is_dir() and f != root / "overlay.json":
            files[str(f.relative_to(root))] = sha(f)
    return files


def verify(kit, output, model=COMPRESSOR):
    package(kit, model)
    meta = output / "overlay.json"
    require(meta.is_file() and not meta.is_symlink(), "Missing manifest")
    data = json.loads(meta.read_text())
    require(data == dict(schema=1, plugin=model.uri, source=ARCHIVE, ttl=model.ttl, files=inventory(output)),
            "Changed UI overlay")
    dest = output / "lv2" / model.bundle
    require(sha(dest / "manifest.ttl") == sha(model.directory / "manifest.ttl") and
            (dest / f"{model.slug}-ui.so").is_file() and (dest / "libcalflv2gui.so").is_file() and
            (dest / f"{model.slug}-peer").is_file() and os.access(dest / f"{model.slug}-peer", os.X_OK),
            "Invalid UI bundle")
    return output / "lv2"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--deesser", action="store_true", help="select Deesser instead of Compressor")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--source", type=Path)
    mode.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    kit = args.kit.resolve(strict=True)
    require(not any(c in str(args.output.resolve()) for c in ":;\n"), "Invalid LV2 search path")
    model = DEESSER if args.deesser else COMPRESSOR
    if args.source:
        build(kit, args.source, args.output, model)
    print(verify(kit, args.output.resolve(strict=True), model))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, TypeError, KeyError, tarfile.TarError, sp.SubprocessError) as error:
        print(f"Calf UI: {error}", file=sys.stderr)
        sys.exit(2)
