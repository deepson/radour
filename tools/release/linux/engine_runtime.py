# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a relocatable Radour host from a matching private Waf tree.

Only the build script's fresh staging directory is changed. Copy local ELF
dependencies recursively and known dlopen targets, never system libraries.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


def dependencies(binary):
    output = subprocess.check_output(["readelf", "-d", binary], text=True,
                                     env=dict(os.environ, LC_ALL="C"))
    for entry in re.findall(r"\((?:RUNPATH|RPATH)\).*?\[([^]]*)\]", output):
        for part in entry.split(":"):
            if part != "$ORIGIN" and not part.startswith("$ORIGIN/"):
                raise ValueError(f"{binary} has a non-relative loader path {part!r}")
    for value in re.findall(r"\(NEEDED\).*?\[([^]]+)\]", output):
        if "/" in value:
            raise ValueError(f"absolute or relative DT_NEEDED in {binary}: {value}")
        yield value


def patchfiles(tree):
    """Use only the shipped, flat MIDNAM directory in the selected build tree."""
    folder = tree / "share/patchfiles"
    if not folder.is_dir() or folder.resolve(strict=True) != folder:
        raise ValueError(f"invalid MIDI patch directory {folder}")
    entries = sorted(folder.glob("*.midnam"))
    if folder / "MIDI.midnam" not in entries:
        raise ValueError("missing general MIDI patch document")
    for item in entries:
        if item.is_symlink() or not item.is_file() or not item.stat().st_size:
            raise ValueError(f"invalid MIDI patch document {item}")
    return [item.relative_to(tree) for item in entries]


def stage(tree, host):
    tree = tree.resolve(strict=True)
    host = host.resolve(strict=True)
    links = host / "lib"
    libs = tree / "build/libs"
    if links.is_symlink() or not links.is_dir() or (host / "ardour").exists():
        raise ValueError("need a fresh engine staging directory")
    local = {}
    for link in links.iterdir():
        source = link.resolve(strict=True)
        if not link.is_symlink() or not source.is_file() or not source.is_relative_to(libs):
            raise ValueError(f"invalid Waf link {link}")
        local[link.name] = source
    if not local:
        raise ValueError("missing Waf libraries")

    with tempfile.TemporaryDirectory(dir=host) as scratch:
        temp = Path(scratch)
        data = temp / "ardour"
        private = temp / "lib"
        private.mkdir()
        scan = [host / "dawlab-engine"]

        def include(path):
            src = tree / path
            if (not src.is_file() or src.resolve(strict=True) != src
                    or not src.is_relative_to(tree) or not src.stat().st_size):
                raise ValueError(f"invalid runtime input {src}")
            target = data / path
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, target)
            if path.suffix == ".so":
                scan.append(target)

        for name in ("system_config", "share/plugin_metadata/plugin_statuses",
                     "share/plugin_metadata/plugin_tags", "build/libs/vamp-plugins/libardourvampplugins.so",
                     "build/libs/backends/dummy/libdummy_audiobackend.so",
                     "build/libs/backends/jack/libjack_audiobackend.so",
                     "build/libs/panners/1in2out/libpan1in2out.so",
                     "build/libs/panners/2in2out/libpan2in2out.so",
                     "build/libs/panners/stereobalance/libpanbalance.so",
                     "build/libs/panners/vbap/libpanvbap.so"):
            include(Path(name))
        patches = patchfiles(tree)
        for document in patches:
            include(document)
        for pattern in ("share/export/*.format", "share/export/*.preset"):
            for preset in tree.glob(pattern):
                include(preset.relative_to(tree))
        for plugin in ("a-comp", "a-delay", "a-eq", "a-exp", "a-fluidsynth", "a-reverb", "reasonablesynth"):
            bundle = libs / "LV2" / (plugin + ".lv2")
            if plugin == "a-fluidsynth" and not bundle.exists():
                continue
            if not (bundle / "manifest.ttl").is_file() or not any(bundle.glob("*.so")):
                raise ValueError(f"incomplete LV2 bundle {bundle}")
            for item in bundle.iterdir():
                if item.suffix in {".so", ".ttl"}:
                    include(item.relative_to(tree))

        copied = set()
        while scan:
            for soname in dependencies(scan.pop()):
                if soname in local and soname not in copied:
                    copied.add(soname)
                    target = private / soname
                    shutil.copy2(local[soname], target)
                    scan.append(target)
        if not any(name.startswith("libardour.so.") for name in copied):
            raise ValueError("missing local libardour dependency")
        links.rename(temp / "links")
        private.rename(links)
        data.rename(host / "ardour")
        print(f"Installed {len(copied)} Waf libraries, JACK, Dummy, panners, Vamp, LV2 and {len(patches)} MIDI patch documents")


if __name__ == "__main__":
    stage(Path(sys.argv[1]), Path(sys.argv[2]))
