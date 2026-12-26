#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage a relocatable Linux x86_64 DAW Lab installation from local build products."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
LIB = Path("lib/ardour9")
DATA = Path("share/ardour9")
DOC = Path("share/dawlab")
CONFIG = Path("etc/ardour9")
LOADER = Path("/lib64/ld-linux-x86-64.so.2")
TOOLS = ("dawlab9-export", "dawlab9-new_session", "dawlab9-new_empty_session")
HELPERS = ("dawlab-installer", "dawlab-windows-vst", "dawlab-rt-check", "dawlab-groups",
           "dawlab-scan-windows", "dawlab-launch-windows", "dawlab-remember-windows", "dawlab-rt-compare", "dawlab-rt-trace",
           "dawlab-compat-check", "dawlab-pair-windows", "dawlab-graphics-check")
RESOURCES = ("export", "mcp", "media", "midi_maps", "osc", "patchfiles",
             "plugin_metadata", "scripts", "templates", "us2400", "web_surfaces")
MODULES = ("backends", "engines", "panners", "surfaces", "vamp")
SHARED = re.compile(r"lib[\w.+-]+\.so(?:\.\d+)*")
LAUNCH = r'''#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
script="$(readlink -f -- "${BASH_SOURCE[0]}")"
base="${script%/@SELF@}"
case "$base" in
    *:*|*';'*) echo 'Переместите DAW Lab в каталог без разделителей путей ( : и ; ).' >&2; exit 1 ;;
esac
export ARDOUR_DLL_PATH="$base/lib/ardour9"
export ARDOUR_DATA_PATH="$base/share/ardour9"
export ARDOUR_CONFIG_PATH="$base/etc/ardour9"
export DAWLAB_LOCALEDIR="$ARDOUR_DATA_PATH/locale"
export SUIL_MODULE_DIR="$ARDOUR_DLL_PATH"
if [[ -f "$base/runtime/yabridge/libyabridge-vst2.so" ]]; then
    export DAWLAB_YABRIDGE_LIBDIR="$base/runtime/yabridge"
fi
export LD_LIBRARY_PATH="$ARDOUR_DLL_PATH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export VAMP_PATH="$ARDOUR_DLL_PATH/vamp${VAMP_PATH:+:$VAMP_PATH}"
export GTK_PATH="$ARDOUR_CONFIG_PATH:$ARDOUR_DLL_PATH${GTK_PATH:+:$GTK_PATH}"
export UBUNTU_MENUPROXY="" ARDOUR_SELF="$base/start.sh"
'''


def directory(path):
    if not stat.S_ISDIR(path.lstat().st_mode):
        raise ValueError(f"Expected a physical directory: {path}")
    return path


def regular(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"Expected a regular file: {path}")
    return path


def child(root, relative):
    """Check all ancestors before looking at an installed entry."""
    path = root
    for part in Path(relative).parts[:-1]:
        path = directory(path / part)
    return path / Path(relative).name


def safe_name(name):
    if "\\" in name or any(ord(char) < 32 for char in name):
        raise ValueError(f"Unsupported path in package: {name!r}")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


class Stage:
    def __init__(self, root):
        self.root = root
        self.links = {}

    def destination(self, relative):
        safe_name(str(relative))
        if Path(relative).is_absolute() or ".." in Path(relative).parts:
            raise ValueError(f"Invalid staged path: {relative}")
        path = self.root / relative
        if path in self.links or os.path.lexists(path):
            raise FileExistsError(f"Package collision: {relative}")
        path.parent.mkdir(parents=True, exist_ok=True)
        return path

    def write(self, relative, text, mode=0o644):
        dest = self.destination(relative)
        dest.write_text(text, encoding="utf-8")
        dest.chmod(mode)

    def copy(self, source, relative, *, links_in=None):
        dest = self.destination(relative)
        if source.is_symlink() and links_in is not None:
            # Work lexically. Never open a link target in the source installation.
            target = Path(os.path.normpath(source.parent / os.readlink(source)))
            if not target.is_relative_to(links_in):
                raise ValueError(f"External link: {relative}")
            self.links[dest] = os.path.relpath(target, source.parent)
            return
        mode = regular(source).stat().st_mode
        shutil.copyfile(source, dest)
        dest.chmod(0o755 if mode & 0o111 else 0o644)

    def tree(self, source, relative):
        """Copy an explicitly selected, self-contained optional payload."""
        def visit(folder, target):
            for entry in sorted(folder.iterdir()):
                safe_name(entry.name)
                if (entry.name in {".cache", ".config", ".git", ".local", "__pycache__", "Examples",
                                   "pfx", "drive_c", "dosdevices", "user.reg"}
                        or entry.suffix in {".ardour", ".history", ".pending", ".pyc"}):
                    raise ValueError(f"Unexpected private content in payload: {entry.name}")
                path = target / entry.name
                if stat.S_ISDIR(entry.lstat().st_mode):
                    # Several payloads may supply disjoint license files.
                    (self.root / path).mkdir(exist_ok=True)
                    visit(entry, path)
                else:
                    self.copy(entry, path, links_in=source)

        directory(source)
        (self.root / relative).mkdir(parents=True, exist_ok=True)
        visit(source, relative)

    def finish_links(self):
        for path, target in self.links.items():
            safe_name(target)
            path.symlink_to(target)
        records = []
        for path, target in sorted(self.links.items()):
            resolved = path.resolve(strict=True)
            if not resolved.is_relative_to(self.root) or resolved in path.parents:
                raise ValueError(f"Invalid staged link: {path.relative_to(self.root)}")
            records.append(f"{path.relative_to(self.root)} -> {target}\n")
        self.write(DOC / "SYMLINKS.txt", "".join(records))

    def manifest(self):
        self.root.chmod(0o755)
        rows = []
        for path in sorted(self.root.rglob("*")):
            if path.is_file():
                rows.append(f"{sha256(path)}  {path.relative_to(self.root)}\n")
            elif not path.is_symlink():
                path.chmod(0o755)
        self.write("SHA256SUMS", "".join(rows))


def active_version(studio):
    # Waf may leave *higher* numbered executables behind after a branch change.
    # Its installed launcher identifies the actual build, regardless of sorting.
    script = regular(child(studio, "bin/ardour9")).read_text(encoding="utf-8")
    versions = set(re.findall(r"/ardour-(9(?:\.\d+)+)(?=[\"'\s]|$)", script))
    if len(versions) != 1:
        raise ValueError("Cannot determine the active Ardour 9 version from bin/ardour9")
    return versions.pop()


RESUME = r'''remember="$base/lib/ardour9/dawlab-remember-windows"
if [[ $# -eq 0 && -z ${DAWLAB_WINDOWS_DATA_HOME:-} && -z ${DAWLAB_WINDOWS_RESUME_SKIP:-} &&
      -f "$remember" && -x "$remember" && ! -L "$remember" ]]; then
    exec "$remember" --resume
fi
unset DAWLAB_WINDOWS_RESUME_SKIP
'''


def launchers(stage, version):
    def script(name, command):
        env = LAUNCH.replace("@SELF@", str(name))
        if name == "start.sh":
            env = env.replace("export ARDOUR_DLL_PATH=", RESUME + "export ARDOUR_DLL_PATH=", 1)
        stage.write(name, env + command + "\n", 0o755)

    script("start.sh", f'exec "$ARDOUR_DLL_PATH/ardour-{version}" "$@"')
    stage.links[stage.destination("bin/ardour9")] = "../start.sh"
    script("bin/ardour9-lua", 'exec "$ARDOUR_DLL_PATH/luasession" "$@"')
    utility = LIB / "utils/ardour-util.sh"
    script(utility, 'case "${0##*/}" in\n    ' + "|".join(TOOLS) + ''')
        exec "$ARDOUR_DLL_PATH/utils/${0##*/}" "$@" ;;
    *) echo "Use a DAW Lab session utility in bin/" >&2; exit 2 ;;
esac''')
    for tool in TOOLS:
        stage.links[stage.destination(Path("bin") / tool)] = "../" + str(utility)


def factory_files(stage, studio):
    # Use the source inventory rather than walking the installation or a home
    # directory. Only resources actually selected by Waf are installed.
    def resource(relative, *, factory=None):
        try:
            file = regular(child(studio, DATA / relative))
        except FileNotFoundError:
            return
        stage.copy(factory or file, DATA / relative)
        if file.suffix == ".svg":
            # Some factory artwork records the designer's export location.
            dest = stage.root / DATA / relative
            image = dest.read_bytes()
            cleaned = re.sub(rb"""\s+inkscape:export-filename\s*=\s*(?:"[^"]*"|'[^']*')""", b"", image)
            if cleaned != image:
                dest.write_bytes(cleaned)

    for name in RESOURCES + ("icons",):
        source = ROOT / ("gtk2_ardour" if name == "icons" else "share") / name
        for file in sorted(source.rglob("*")):
            if file.is_symlink() or not file.is_file() or file.name == "wscript":
                continue
            # Device profiles and export presets are shipped from the checkout.
            # Do not read the contents of any installed profile or preset.
            factory = file if file.suffix in {".profile", ".preset"} else None
            resource(file.relative_to(source.parent), factory=factory)

    for theme in (ROOT / "gtk2_ardour/themes").glob("*-ardour.colors"):
        resource(Path("themes") / theme.name.replace("-ardour.", "-dawlab."))
    for name in ("chords.txt", "ArdourMono.ttf", "ArdourSans.ttf"):
        resource(name)
    for name in ("splash", "small-splash", *(f"icon_{n}px" for n in (16, 22, 32, 48, 256, 512))):
        resource(f"resources/DAWLab-{name}.png")
    languages = directory(child(studio, DATA / "locale"))
    for language in sorted(languages.iterdir()):
        if re.fullmatch(r"[a-z]{2,3}(?:_[A-Z]{2})?(?:@[a-z]+)?", language.name):
            for name in ("ytk9", "ardour9", "gtkmm2ext3", "gtk2_ardour9"):
                resource(f"locale/{language.name}/LC_MESSAGES/{name}.mo")
    for name in ("ardour.keys", "ardour.menus", "clearlooks.ardoursans.rc", "clearlooks.rc",
                 "default_ui_config", "system_config"):
        stage.copy(child(studio, CONFIG / name), CONFIG / name)


def native_files(stage, studio, version):
    library = directory(child(studio, LIB))
    required = [f"ardour-{version}", "luasession", *(f"utils/{name}" for name in TOOLS)]
    for name in required + [f"hardour-{version}", "ardour-avahi", "ardour-exec-wrapper",
                            "ardour-request-device", "ardour-vst-scanner", "ardour-vst3-scanner",
                            "sanityCheck", *HELPERS]:
        path = child(library, name)
        if name not in required and not os.path.lexists(path):
            continue
        if not regular(path).stat().st_mode & 0o111:
            raise ValueError(f"Not executable: {name}")
        if name in HELPERS:
            data = path.read_bytes()
            if (not data.startswith(b"#!") or b"python3" not in data.splitlines()[0]
                    or os.fsencode(studio) in data or os.fsencode(ROOT) in data):
                raise ValueError(f"Expected a relocatable Python 3 helper: {name}")
        stage.copy(path, LIB / name)
    for subdir in ("", *MODULES):
        folder = directory(library / subdir)
        for file in sorted(folder.iterdir()):
            if SHARED.fullmatch(file.name):
                stage.copy(file, LIB / subdir / file.name, links_in=library)
    for bundle in sorted((ROOT / "libs/plugins").glob("*.lv2")):
        relative = LIB / "LV2" / bundle.name
        installed = child(studio, relative)
        if not os.path.lexists(installed):
            continue
        directory(installed)
        for name in (bundle.stem + ".so", *(p.stem for p in bundle.glob("*.ttl.in"))):
            if name in ("manifest.ttl", bundle.stem + ".so") or os.path.lexists(installed / name):
                stage.copy(installed / name, relative / name)
    for name in ("libardour.so.3", "backends/libdummy_audiobackend.so", "LV2/a-eq.lv2/manifest.ttl"):
        if not os.path.lexists(stage.root / LIB / name) and stage.root / LIB / name not in stage.links:
            raise ValueError(f"Missing native component: {name}")


def optional_files(stage, lv2, runtime):
    if lv2:
        bundles = sorted(directory(child(lv2, "lib/lv2")).glob("*.lv2"))
        if not bundles:
            raise ValueError("No LV2 bundles")
        for bundle in bundles:
            regular(directory(bundle) / "manifest.ttl")
            relative = LIB / "LV2" / bundle.name
            stage.destination(relative)  # Reject a duplicate bundle even with disjoint files.
            stage.tree(bundle, relative)
    if runtime:
        stage.tree(runtime / "runtime", Path("runtime"))
    for payload in (lv2, runtime):
        if payload and os.path.lexists(payload / "share") and os.path.lexists(child(payload, DOC)):
            stage.tree(payload / DOC, DOC)


PROJECT_ASSETS = ("new_project.py", "generate.py", "cue_reader.py", "README.md",
                  "two-voices.xml", "empty.xml")


# The two UI-only overlays must be paired with the exact packaged DSP
# and port declarations. Never add a second plugin binary to LV2_PATH.
EDITORS = {
    "deesser": ("ce7bff4a86b1a295431d2b3ac1826a997b19790ea596c21ef35b90b2ade147b8", "calf.lv2",
                {"calf.so": "2f427deeb979aa70825e0ae75693eb444d41a6fff7862433fa157389aed6bec3",
                 "Deesser.ttl": "a7aae7b6ec3d9ea818f16ea9dde5fcbdf3cf842379856a5c1b9422ffeaffb1b1",
                 "manifest.ttl": "fad039b9e3aa592487c8b2186f4ab1a2443f2db8d92c0f9397d73ba4f84bb528"}),
    "calf": ("fb847015523ceebfcd96d8dcfa610925f2b3ed8f0fe72813de9b71cdab41dfbd", "calf.lv2",
             {"calf.so": "2f427deeb979aa70825e0ae75693eb444d41a6fff7862433fa157389aed6bec3",
              "Compressor.ttl": "fca2e638c8bc86c5a5a90bfa2dea31aff2d1734aabfe35f7d47129192a747d3d",
              "manifest.ttl": "fad039b9e3aa592487c8b2186f4ab1a2443f2db8d92c0f9397d73ba4f84bb528"}),
    "eq10q": ("2c813343dc96836f2a2ce4d96ef4bd01545a8579f384ef32c771904c8f758e8d", "sapistaEQv2.lv2",
              {"eq10qs.so": "0b95e4b93cd6d00ade3de926cfc1b4c6a5fb865976385e4382610b3f33c6e8b5",
               "eq10qs.ttl": "34940fa43eb9f4f9bb6e022a0b5f4c3c33fc01d78223bb1a35cf638a9e40550e",
               "manifest.ttl": "c9ed98eaf4e4067365029557bfa58cbea6c10be4439c50a985d2e20e2e6cbcc1"}),
}


def editor_files(stage, source):
    def checked(path, expected):
        content = regular(path).read_bytes()
        if hashlib.sha256(content).hexdigest() != expected:
            raise ValueError(f"Unverified UI component: {path.name}")
        return content

    for key, (manifest, name, pins) in EDITORS.items():
        # A two-editor kit from preview 61 remains a valid input.
        if key == "deesser" and not os.path.lexists(source / key):
            continue
        bank = stage.root / LIB / "LV2" / name
        for file, digest in pins.items():
            checked(bank / file, digest)
        folder = directory(source / key)
        dest = DOC / "editors" / key
        stage.copy(folder / "overlay.json", dest / "overlay.json")
        info = json.loads(checked(stage.root / dest / "overlay.json", manifest))
        for file, digest in info["files"].items():
            stage.copy(child(folder, file), dest / file)
            packed = stage.root / dest / file
            checked(packed, digest)
            if file.endswith("-peer") and not os.access(packed, os.X_OK):
                raise ValueError(f"Missing UI executable mode: {file}")
    stage.copy(ROOT / "tools/lab/ui_peer/README-editors.md", DOC / "editors/README.md")


def project_files(stage, kit):
    """Only take the launch script and factory templates, never an existing session."""
    command = Path("bin/dawlab-new-project")
    source = regular(child(kit, command))
    if not source.stat().st_mode & 0o111 or not source.read_bytes().startswith(b"#!/bin/bash\n"):
        raise ValueError("Expected the project wizard launcher")
    stage.copy(source, command)
    for name in PROJECT_ASSETS:
        relative = DOC / "new-project" / name
        source = regular(child(kit, relative))
        if not source.stat().st_size or source.stat().st_mode & 0o111:
            raise ValueError(f"Invalid factory asset: {name}")
        stage.copy(source, relative)


def dependencies(stage, version):
    """Use glibc's list mode for native binaries only. No plugin or DAW entry point."""
    library = stage.root / LIB
    external = set()
    count = 0
    for file in sorted(library.rglob("*")):
        if file.is_symlink() or not file.is_file():
            continue
        with file.open("rb") as stream:
            header = stream.read(20)
        if not header.startswith(b"\x7fELF"):
            if SHARED.fullmatch(file.name) or file.suffix == ".so" or file.name in TOOLS or file.name in (
                    f"ardour-{version}", "luasession"):
                raise ValueError(f"Not an ELF binary: {file.name}")
            continue
        if header[4:6] != b"\x02\x01" or header[18:20] != b"\x3e\x00":
            raise ValueError(f"Expected x86_64 ELF: {file.name}")
        count += 1
        result = subprocess.run([LOADER, "--list", file], env={"LC_ALL": "C", "LD_LIBRARY_PATH": str(library)},
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=15)
        log = os.fsdecode(result.stdout)
        if result.returncode or "not found" in log:
            raise ValueError(f"Unresolved dependencies in {file.relative_to(stage.root)}\n{log}")
        for name, location in re.findall(r"^\s*(\S+) => (.+?) \(0x[0-9a-f]+\)", log, re.M):
            if not Path(location).resolve().is_relative_to(stage.root):
                external.add(name)
    stage.write(DOC / "DEPENDENCIES.txt",
                f"DAW Lab {version} · Linux x86_64 · glibc · Bash · GNU readlink · Python 3.11+\n"
                f"Checked {count} native ELF files on the assembly host. Optional runtime excluded.\n"
                "External libraries, including transitive dependencies on this host\n"
                + "".join(f"{name}\n" for name in sorted(external)))
    return count, len(external)


def publish(source, target):
    # A concurrent creator must win even if it created an empty directory.
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    if rename(-100, os.fsencode(source), -100, os.fsencode(target), 1):  # AT_FDCWD, RENAME_NOREPLACE
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), target)


def assemble(studio, out, lv2=None, runtime=None, projects=None, editors=None):
    if platform.system() != "Linux" or platform.machine() != "x86_64" or not LOADER.is_file():
        raise ValueError("Requires Linux x86_64 with glibc")
    inputs = [directory(p).resolve() if p is not None else None for p in (studio, lv2, runtime, projects, editors)]
    studio, lv2, runtime, projects, editors = inputs
    out = out.parent.resolve(strict=True) / out.name
    if os.path.lexists(out):
        raise FileExistsError(out)
    if any(p and out.is_relative_to(p) for p in inputs):
        raise ValueError("Output must be outside the input installations")
    if any(c in str(out) for c in ":;\n\r"):
        raise ValueError("Unsupported path separator in output")
    version = active_version(studio)
    with tempfile.TemporaryDirectory(prefix=".dawlab-", dir=out.parent) as tmp:
        stage = Stage(Path(tmp) / "payload")
        stage.root.mkdir()
        native_files(stage, studio, version)
        factory_files(stage, studio)
        launchers(stage, version)
        stage.copy(ROOT / "COPYING", "COPYING")
        stage.copy(ROOT / "rust-daw/COPYING", DOC / "licenses/DAWLab-GPL-3.0.txt")
        optional_files(stage, lv2, runtime)
        if projects:
            project_files(stage, projects)
        if editors:
            editor_files(stage, editors)
        stage.finish_links()
        checked, external = dependencies(stage, version)
        stage.manifest()
        publish(stage.root, out)
    print(f"DAW Lab {version}, {checked} native ELF files, {external} external dependencies. {out}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--studio", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--lv2", type=Path)
    parser.add_argument("--editors", type=Path, help="directory with verified Calf and EQ10Q UI overlays")
    parser.add_argument("--runtime", type=Path)
    parser.add_argument("--projects", type=Path, help="factory kit from dub_template/prepare.py")
    args = parser.parse_args()
    try:
        assemble(**vars(args))
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"assemble: {error}\n")


if __name__ == "__main__":
    main()
