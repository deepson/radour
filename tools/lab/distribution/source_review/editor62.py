#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the Deesser GUI with a clean build of just its pinned editor sources."""
import argparse
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify62 import DATA, LV2, HERE, checked, regular, clean, require, digest, sha, write, encoded

STUDIO = "089acc3d25c7c68e8f041c435b4a73bd66c470bf86873be4c4cb01d877fa5f76"
SNAPSHOT = "ebc6fbd511fca093acf851b3c4aee7c344e7b711"
RECIPES = "7eab77bc1e7747beccd45aaa5f8726c7233af8323af7e6901355c48403b0be68"
OVERLAY = "ce7bff4a86b1a295431d2b3ac1826a997b19790ea596c21ef35b90b2ade147b8"
ARCHIVE = "2d304eed88e87438b2b8857a2f4480046bf4003bce2e17a042abdbbf7d59122f"
MODEL = "http://calf.sourceforge.net/plugins/Deesser"
BANK = LV2 + "calf.lv2/"
EDITOR = DATA + "editors/deesser/"
BUNDLE = "lv2/dawlab-deesser-ui.lv2/"
SRC = "tools/lab/ui_peer/calf/"
ELF = ("deesser-ui.so", "deesser-peer", "libcalflv2gui.so")
RECIPE = DATA + "licenses/calf/recipe/source.tar.gz"
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "GIT_OPTIONAL_LOCKS": "0",
       "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}


def manifest(studio):
    return {line[66:]: line[:64] for line in checked(studio / "SHA256SUMS", STUDIO).decode().splitlines()}


def recipes(local=None):
    """The optional source root is a *verified source kit* and only fixed filenames are read."""
    pinned = json.loads(checked(HERE / "recipes-62.json", RECIPES))
    if local is None and (HERE.parent / "studio62/recipes").is_dir():
        local = HERE.parent / "studio62/recipes"
    repo = local or HERE.parents[3]
    data = {}
    for name, expected in pinned.items():
        path = repo / clean(name)
        if local or (path.is_file() and digest(regular(path)) == expected):
            data[name] = checked(path, expected)
        else:
            result = subprocess.run(
                ["/usr/bin/git", "--no-lazy-fetch", "--no-replace-objects", "-c", "protocol.allow=never",
                 "cat-file", "blob", SNAPSHOT + ":" + name],
                cwd=repo, env=ENV, capture_output=True, stdin=subprocess.DEVNULL, check=False)
            require(result.returncode == 0 and sha(result.stdout) == expected, f"Missing pinned file {name}")
            data[name] = result.stdout
    return data


def source_bytes(studio, pins):
    inputs = checked(studio / RECIPE, pins[RECIPE])
    with tarfile.open(fileobj=io.BytesIO(inputs), mode="r:gz") as outer:
        entry = outer.getmember("source/calf-0.90.9.tar.gz")
        require(entry.isfile() and entry.size == 16125760, "Unexpected Calf source")
        data = outer.extractfile(entry).read()
    require(sha(data) == ARCHIVE, "Wrong Calf source SHA-256")
    return data


def deesser_resources(data, recipe):
    expected = {BUNDLE + "manifest.ttl": sha(recipe[SRC + "deesser/manifest.ttl"])}
    resources = {}
    theme = "styles/Calf_Default/"
    with tarfile.open(fileobj=io.BytesIO(data), mode="r|gz") as archive:
        for entry in archive:
            require(entry.isdir() or entry.isfile(), "Unsupported Calf archive member")
            if entry.isdir():
                continue
            name = clean(entry.name).relative_to("calf-0.90.9").as_posix()
            if name in ("AUTHORS", "COPYING", "COPYING.ASSETS", "COPYING.GPL"):
                expected[name] = sha(archive.extractfile(entry).read())
            elif name.startswith("gui/"):
                rel = name.removeprefix("gui/")
                if rel == "gui/deesser.xml" or (rel.startswith(theme) and rel.endswith(".png")):
                    raw = archive.extractfile(entry).read()
                    resources[BANK + "resources/" + rel] = raw
                    if rel.endswith(".xml"):
                        require(raw.count(b'cond="directlink"') == 1, "Unsupported XML")
                        raw = raw.replace(b'cond="directlink"', b'cond="lv2gui"')
                    expected[BUNDLE + "share/calf/" + rel] = sha(raw)
                elif rel == theme + "gtk.rc.in":
                    raw = archive.extractfile(entry).read()
                    location = ("/proc/self/cwd/share/calf/" + theme.rstrip("/")).encode()
                    expected[BUNDLE + "share/calf/" + theme + "gtk.rc"] = sha(raw.replace(b"@guidatadir@", location))
    require(len(resources) == 59 and len(expected) == 65, "Incomplete Deesser sources")
    return expected, resources


def inputs(studio, recipe):
    pins = manifest(studio)
    original = source_bytes(studio, pins)
    spec = json.loads(checked(studio / EDITOR / "overlay.json", OVERLAY))
    require(spec["plugin"] == MODEL and spec["source"] == ARCHIVE and
            spec["ttl"] == pins[BANK + "Deesser.ttl"], "Wrong editor model")
    derived, resources = deesser_resources(original, recipe)
    elfs = {}
    for name in ELF:
        key = BUNDLE + name
        elfs[name] = pins[EDITOR + key]
        derived[key] = elfs[name]
    require(spec["files"] == derived, "Deesser receipt does not match recipe or packaged files")
    compare_files(studio / EDITOR, {**derived, "overlay.json": OVERLAY})
    for key, raw in resources.items():
        require(sha(raw) == pins[key] == digest(regular(studio / key)), "Bank and upstream assets differ")
    for key in ("calf.so", "Deesser.ttl", "manifest.ttl"):
        path = BANK + key
        resources[path] = checked(studio / path, pins[path])
    resources[DATA + "lv2.json"] = checked(studio / DATA / "lv2.json", pins[DATA + "lv2.json"])
    return original, resources, {**derived, "overlay.json": OVERLAY}, elfs


def compare_files(folder, expected):
    require(folder.resolve() == folder.absolute(), "Linked editor directory")
    actual = {}
    for path in folder.rglob("*"):
        require(not path.is_symlink(), "Unexpected editor link")
        if not path.is_dir():
            actual[path.relative_to(folder).as_posix()] = digest(regular(path))
    require(actual == expected, "Editor file set or content mismatch")
    peer = folder / BUNDLE / "deesser-peer"
    require(peer.stat().st_mode & 0o111, "Deesser peer is not executable")


def command(root):
    # A separate network namespace leaves the loopback interface down. No host
    # home, display, audio device, plugin directory, session or executable from Studio.
    return [
        "/usr/bin/unshare", "--user", "--map-root-user", "--net",
        "/usr/bin/bwrap", "--unshare-pid", "--unshare-ipc", "--die-with-parent", "--new-session",
        "--clearenv", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "HOME", "/tmp",
        "--ro-bind", "/usr", "/usr", "--tmpfs", "/usr/lib/lv2",
        "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
        "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp",
        "--ro-bind", str(root / "input"), "/input", "--bind", str(root / "out"), "/out",
        "--chdir", "/tmp", "--", "/usr/bin/python3", "-IB", "/input/" + SRC + "build.py",
        "/input/kit", "/out/ui", "--deesser", "--source", "/input/calf.tar.gz",
    ]


def rebuild(studio, work, local=None):
    require(not work.resolve().is_relative_to(studio.resolve()), "Do not build in Studio")
    recipe = recipes(local)
    original, resources, expected, elfs = inputs(studio, recipe)
    with tempfile.TemporaryDirectory(dir=work, prefix="deesser-only-") as tmp:
        root = Path(tmp).resolve()
        (root / "out").mkdir()
        for name, raw in recipe.items():
            write(root / "input", name, raw)
        write(root / "input", "calf.tar.gz", original)
        for name, raw in resources.items():
            write(root / "input/kit", name, raw)
        run = subprocess.run(command(root), env=ENV, capture_output=True, check=False,
                             stdin=subprocess.DEVNULL, timeout=360)
        require(run.returncode == 0, "Isolated editor compilation failed: " +
                (run.stdout + run.stderr)[-1800:].decode(errors="replace"))
        compare_files(root / "out/ui", expected)
    tools = {name: digest(Path("/usr/bin", name).resolve()) for name in ("g++", "cmake", "ninja", "pkg-config")}
    return {"schema": 1, "editor": MODEL, "studio": STUDIO, "overlay_sha256": OVERLAY,
            "source": ARCHIVE, "recipe_pins": RECIPES, "recipe_commit": SNAPSHOT,
            "tools": tools, "equal_files_including_receipt": len(expected), "elf_sha256": elfs,
            "executed_editor": False, "built_dsp": False, "network_namespace": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--studio", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--recipes", type=Path, help="Optional directory studio62/recipes in the reviewed sources")
    args = parser.parse_args()
    sys.stdout.buffer.write(encoded(rebuild(args.studio, args.work, args.recipes)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, tarfile.TarError, subprocess.TimeoutExpired) as error:
        sys.exit(f"Review failed: {error}")
