#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only, offline audit of an assembled DAW Lab Studio directory on Linux.

No package code, loader, shell, plugin registry or external command runs here.
Audit a finished, quiescent tree. A self-contained checksum is not a signature.
"""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import posixpath
import re
import stat
import struct
import sys
from urllib.parse import unquote

LIB = "lib/ardour9/"
LV2 = LIB + "LV2/"
FACTORY_LV2 = {f"{name}.lv2" for name in
               ("a-comp", "a-delay", "a-eq", "a-exp", "a-fluidsynth", "a-reverb", "a-vapor", "reasonablesynth")}
DOC = "share/dawlab/"
SUMS = "SHA256SUMS"
LINKS = DOC + "SYMLINKS.txt"
DEPS = DOC + "DEPENDENCIES.txt"
LICENSE = DOC + "licenses/DAWLab-GPL-3.0.txt"
LINFO = DOC + "lv2.json"
RINFO = DOC + "runtime.json"
TOOLS = ("dawlab9-new_session", "dawlab9-new_empty_session", "dawlab9-export")
HELPERS = ("dawlab-installer", "dawlab-windows-vst", "dawlab-rt-check", "dawlab-groups",
           "dawlab-scan-windows", "dawlab-launch-windows", "dawlab-remember-windows", "dawlab-rt-compare", "dawlab-rt-trace",
           "dawlab-compat-check", "dawlab-pair-windows", "dawlab-graphics-check")
EMPTY_FACTORY = "share/ardour9/plugin_metadata/plugin_statuses"
LAUNCH = ("start.sh", "bin/ardour9-lua", LIB + "utils/ardour-util.sh")
BASE = (SUMS, LINKS, DEPS, "COPYING", LICENSE, "bin/ardour9", LIB + "libardour.so.3",
        LIB + "luasession", LIB + "backends/libdummy_audiobackend.so",
        "etc/ardour9/system_config", "etc/ardour9/default_ui_config",
        "etc/ardour9/ardour.menus", "etc/ardour9/ardour.keys",
        LV2 + "a-eq.lv2/manifest.ttl", LV2 + "a-eq.lv2/a-eq.so", *LAUNCH)
RUNTIME = {
    "wine": ["bin/wine", "bin/wineserver", "share/wine/wine.inf"],
    "yabridge": ["libyabridge-vst2.so", "libyabridge-vst3.so", "yabridge-host.exe"],
    "dxvk": ["x64/dxgi.dll", "x64/d3d11.dll", "x64/d3d9.dll", "x64/d3d10core.dll"],
    "vkd3d-proton": ["x64/d3d12.dll", "x64/d3d12core.dll"],
}
PRIVATE = {".cache", ".config", ".local", ".git", ".ssh", ".wine", ".vst", ".vst3",
           "drive_c", "dosdevices", "wineprefix", "pfx", "user.reg", "userdef.reg",
           "system.reg", "examples", "instant.xml", "recent", "recent_sessions",
           "interchange", "dead", "dead_sounds", "externals", "peaks", "analysis", "plugin_statuses", "session.rc",
           "ardour_ui.conf", "ardour.rc", ".env", "id_rsa", "id_ed25519"}
PRIVATE_EXT = (".ardour", ".ardour.bak", ".history", ".pending", ".reclog", ".peak",
               ".p12", ".pem", ".key", ".sqlite", ".sqlite3", ".log", ".swp", "~")
META = {SUMS, LINKS, DEPS, LINFO, RINFO, RINFO + ".sha256", *LAUNCH}
HOST = ("/usr/lib", "/lib64", "/usr/lib64", "/usr/lib/x86_64-linux-gnu", "/lib/x86_64-linux-gnu",
        "/usr/lib/pulseaudio", "/usr/lib/x86_64-linux-gnu/pulseaudio")
SONAME = re.compile(r"[a-zA-Z0-9_+.-]+\.so(?:\.[a-zA-Z0-9_+.-]+)?")
HEX = re.compile("[0-9a-f]{64}")
MANIFEST_LIMIT = 16 * 1024**2
UNVERIFIED = [
    "independent signature and provenance",
    "complete corresponding sources, build instructions and third-party notices",
    "absence of personal data beyond the static checks",
    "loader resolution, ABI, dlopen, graphics, audio devices and plugin execution",
]


class Invalid(ValueError):
    """A fixed, printable finding code, never text from the package."""


def check(value, code):
    if not value:
        raise Invalid(code)


def relative(path):
    return (isinstance(path, str) and path not in ("", ".") and not path.startswith("/")
            and posixpath.normpath(path) == path and ".." not in path.split("/")
            and not re.search(r"[\\\x00-\x1f\x7f]", path))


def local_ref(directory, target):
    """Reject paths leaving the bundle even when an outside component re-enters it."""
    check(target and not target.startswith("/") and not re.search(r"[\\\x00-\x1f]", target),
          "external_reference")
    resolved = posixpath.normpath(posixpath.join(directory, target))
    check(relative(resolved), "external_reference")
    return resolved


def pairs(entries):
    result = {}
    for key, value in entries:
        check(key not in result, "duplicate_key")
        result[key] = value
    return result


def dynamic(file, size):
    """Read ELF64 LE program headers and the dynamic string table without loading the file."""
    def chunk(offset, length):
        check(offset + length <= size, "truncated_elf")
        file.seek(offset)
        part = file.read(length)
        check(len(part) == length, "truncated_elf")
        return part

    header = chunk(0, 64)
    check(header[:7] == b"\x7fELF\x02\x01\x01" and header[18:20] == b"\x3e\x00"
          and header[16:18] in (b"\x02\0", b"\x03\0"), "wrong_elf_arch")
    phoff = struct.unpack_from("<Q", header, 32)[0]
    width, count = struct.unpack_from("<HH", header, 54)
    check(width == 56 and 0 < count <= 2048, "invalid_program_headers")
    loads, tags = [], []
    for kind, _, offset, addr, _, length, _, _ in struct.iter_unpack("<IIQQQQQQ", chunk(phoff, width * count)):
        check(offset + length <= size or not length, "bad_elf_segment")
        if kind == 1:
            loads.append((addr, offset, length))
        if kind == 3:
            check(length < 1024 and chunk(offset, length) in (
                b"/lib64/ld-linux-x86-64.so.2\0", b"/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2\0"
            ), "unusual_loader")
        if kind == 2:
            check(0 < length <= 1024 * 1024 and not length % 16, "bad_dynamic_table")
            for tag, value in struct.iter_unpack("<QQ", chunk(offset, length)):
                if not tag:
                    break
                tags.append((tag, value))
    check(loads, "elf_without_load_segments")
    if not tags:
        return set(), []  # Wine may ship a statically linked preloader.
    table = dict(tags)
    start, length = table.get(5, 0), table.get(10, 0)
    check(0 < length <= 64 * 1024**2, "bad_string_table")
    base = next((off + start - va for va, off, span in loads if va <= start and start + length <= va + span), None)
    check(base is not None, "missing_string_table")
    strings = chunk(base, length)
    needed, paths = set(), []
    for tag, index in tags:
        if tag not in (1, 15, 29):
            continue
        end = strings.find(b"\0", index)
        check(index < end and end - index < 4096, "bad_dynamic_string")
        name = strings[index:end].decode("utf-8")
        if tag == 1:
            check(SONAME.fullmatch(name), "invalid_needed")
            needed.add(name)
        else:
            paths.extend(name.split(":"))
    return needed, paths


class Auditor:
    def __init__(self):
        self.issues = set()
        self.files = {}
        self.dirs = set()
        self.links = {}
        self.contents = {}
        self.needed = {}
        self.stats = {}
        self.ttl_refs = []
        self.wine_wrapper = False

    def issue(self, code, location="", level="error"):
        # Never include payload strings, absolute filenames, exception text or link targets.
        self.issues.add((level, code, location))

    def guard(self, key, func):
        try:
            func()
        except (ValueError, KeyError, TypeError, IndexError, AttributeError, OSError,
                OverflowError, struct.error, RecursionError) as error:
            self.issue(str(error) if isinstance(error, Invalid) else "invalid_data", key)

    def visit(self, directory, prefix=""):
        for leaf in sorted(os.listdir(directory)):
            name = prefix + leaf
            if (not relative(name) or os.fsencode(name).decode("utf-8", "ignore") != name
                    or (leaf.casefold() in PRIVATE and name != EMPTY_FACTORY)
                    or leaf.casefold().endswith(PRIVATE_EXT)
                    or leaf.casefold().startswith((".ardour", ".dawlab-copy"))
                    or (name != "share/ardour9/media/click-120bpm.flac" and leaf.casefold().endswith(
                        (".wav", ".flac", ".mp3", ".mp4", ".mkv", ".ass", ".srt", ".aiff", ".ogg")))
                    or name.startswith(("etc/ardour8/", "share/ardour8/", "lib/ardour8/"))
                    or (not prefix and leaf not in ("bin", "etc", "lib", "share", "runtime",
                                                     "start.sh", "COPYING", SUMS))):
                self.issue("private_or_unexpected_entry", "<redacted>")
                continue
            st = os.stat(leaf, dir_fd=directory, follow_symlinks=False)
            if name == EMPTY_FACTORY and (not stat.S_ISREG(st.st_mode) or st.st_size > 1):
                self.issue("nonempty_plugin_profile", name)
                continue
            if stat.S_ISLNK(st.st_mode):
                self.links[name] = os.readlink(leaf, dir_fd=directory)
                continue
            if st.st_mode & (stat.S_ISUID | stat.S_ISGID | stat.S_IWOTH):
                self.issue("excessive_permissions", name)
            if stat.S_ISDIR(st.st_mode):
                self.dirs.add(name)
                fd = os.open(leaf, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
                try:
                    self.visit(fd, name + "/")
                finally:
                    os.close(fd)
            elif stat.S_ISREG(st.st_mode) and st.st_nlink == 1:
                self.guard(name, lambda: self.scan(directory, leaf, name))
            else:
                self.issue("special_or_hardlinked_file", name)

    def scan(self, parent, leaf, name):
        fd = os.open(leaf, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(fd, "rb") as file:
            st = os.fstat(fd)
            check(stat.S_ISREG(st.st_mode) and st.st_nlink == 1, "changed_during_audit")
            sha = hashlib.sha256()
            header = file.peek(4)[:4]
            if name == EMPTY_FACTORY:
                check(header in (b"", b"\n"), "nonempty_plugin_profile")
            is_elf = header == b"\x7fELF"
            binary = is_elf or header.startswith(b"MZ")
            bridge = name == "runtime/yabridge/yabridge-host.exe"
            if bridge and header.startswith(b"#!"):
                self.wine_wrapper = True
            elif bridge or (name.startswith(("runtime/dxvk/", "runtime/vkd3d-proton/"))
                            and name.endswith(".dll")):
                # Graphics packs and the native Windows bridge require PE, not an ELF renamed to .dll.
                check(header.startswith(b"MZ") and st.st_size >= 64, "invalid_windows_header")
                file.seek(60)
                offset, = struct.unpack("<I", file.read(4))
                check(64 <= offset <= st.st_size - 24, "invalid_windows_header")
                file.seek(offset)
                machine = b"\x4c\x01" if "/x32/" in name or "/x86/" in name else b"\x64\x86"
                check(file.read(6) == b"PE\0\0" + machine, "wrong_windows_machine")
                file.seek(0)
            if name.startswith(LIB) and leaf in HELPERS:
                check(st.st_mode & 0o111 and header.startswith(b"#!") and b"python3" in file.peek(128).splitlines()[0],
                      "invalid_python_helper")
            prev = b""
            for block in iter(lambda: file.read(1024 * 1024), b""):
                sha.update(block)
                data = prev + block
                prev = data[-128:]
                if any(token in data for token in (b"/home/", b"/Users/", b"C:\\Users\\", b"/run/user/",
                                                   b"/root/.config/", b"%2Fhome%2F")):
                    self.issue("home_reference", name, "release" if binary else "error")
                if any(token in data for token in (b"BEGIN PRIVATE KEY-----", b"BEGIN OPENSSH PRIVATE KEY-----")):
                    self.issue("private_material", name)
                if binary and (b"/usr/share/calf" in data or b"/usr/lib/ardour" in data):
                    self.issue("embedded_system_path", name, "warning")
                if (name in LAUNCH or name.startswith("etc/ardour9/")) and any(
                        token in data for token in (b"/usr/local/", b"/usr/lib/", b"/usr/share/",
                                                    b"/usr/bin/ardour", b"exec /bin/ardour", b"/var/tmp/",
                                                    b"/.config/ardour", b"/.wine/", b"/.vst/",
                                                    b"/opt/", b"/mnt/", b"/media/", b"/tmp/")):
                    self.issue("absolute_install_path", name)
            self.files[name] = {"size": st.st_size, "mode": stat.S_IMODE(st.st_mode), "sha256": sha.hexdigest()}
            if name in META or (name.startswith(LV2) and name.endswith(".ttl")):
                check(st.st_size <= MANIFEST_LIMIT, "oversize_metadata")
                file.seek(0)
                data = file.read()
                if name in META:
                    self.contents[name] = data
                else:
                    ttl = "\n".join(line for line in data.decode("utf-8").splitlines()
                                    if not line.lstrip().startswith("#"))
                    for ref in re.findall(r"<([^<>\s]+\.(?:ttl|so))>", ttl):
                        self.ttl_refs.append((name, unquote(ref)))
            if is_elf:
                self.needed[name], path = dynamic(file, st.st_size)
                for item in path:
                    item = item.replace("${ORIGIN}", "$ORIGIN")
                    check(item == "$ORIGIN" or item.startswith("$ORIGIN/"), "nonportable_rpath")
                    local_ref(posixpath.dirname(name), item.replace("$ORIGIN", ".", 1))
            elif name.startswith(LIB) and SONAME.fullmatch(leaf):
                self.issue("missing_elf", name)

    def resolve(self, name):
        seen = set()
        while name in self.links:
            check(name not in seen and len(seen) < 40, "link_cycle")
            seen.add(name)
            folder = posixpath.dirname(name)
            # Do not normalize through a link in an intermediate component.
            for part in self.links[name].split("/")[:-1]:
                folder = local_ref(folder, part or ".") if part != ".." else posixpath.dirname(folder)
                check(folder in self.dirs or folder == "", "link_parent_missing")
            name = local_ref(posixpath.dirname(name), self.links[name])
        check(name in self.files, "missing_link_target")
        return name

    def inventory(self):
        for name in sorted(self.links):
            self.guard(name, lambda: self.files.update({name: self.files[self.resolve(name)]}))
        links = self.contents[LINKS].decode("utf-8").splitlines()
        check(sorted(links) == sorted(f"{k} -> {v}" for k, v in self.links.items()), "link_manifest_mismatch")
        parsed = {}
        for row in self.contents[SUMS].decode("utf-8").splitlines():
            sha, sep, path = row.partition("  ")
            check(sep and HEX.fullmatch(sha) and relative(path) and path not in parsed, "bad_checksum_manifest")
            parsed[path] = sha
        actual = self.files.keys() - {SUMS}
        if parsed.keys() - actual:
            self.issue("missing_or_excluded_manifest_entries", SUMS)
        for name in sorted(actual):
            if parsed.get(name) != self.files[name]["sha256"]:
                self.issue("checksum_mismatch" if name in parsed else "not_in_manifest", name)
        self.stats.update(files=len(actual), symlinks=len(self.links),
                          manifest_sha256=self.files[SUMS]["sha256"])

    def core(self):
        helpers = [h for h in HELPERS if LIB + h in self.files]
        self.stats["python_helpers"] = helpers
        command = "bin/dawlab-new-project"
        assets = [DOC + "new-project/" + name for name in
                  ("new_project.py", "generate.py", "cue_reader.py", "README.md", "two-voices.xml", "empty.xml")]
        if command in self.files or any(name in self.files for name in assets):
            for name in (command, *assets):
                if not self.files.get(name, {}).get("size"):
                    self.issue("missing_project_asset", name)
            self.stats["project_wizard"] = True
        self.stats["audio_backends"] = sorted(posixpath.basename(k) for k in self.needed
                                             if k.startswith(LIB + "backends/"))
        if not any("dummy" not in name for name in self.stats["audio_backends"]):
            self.issue("only_dummy_backend", "core", "warning")
        if len(helpers) != len(HELPERS):
            self.issue("optional_helpers_missing", "core", "warning")
        for name in BASE:
            if name not in self.files or (name != LINKS and not self.files[name]["size"]):
                self.issue("missing_core_file", name)
        for tool in TOOLS:
            check(self.resolve("bin/" + tool) == LAUNCH[2], "wrong_tool_target")
        check(self.resolve("bin/ardour9") == "start.sh", "wrong_start_target")
        for name in LAUNCH:
            text = self.contents[name].decode("utf-8")
            check(self.files[name]["mode"] & 0o111 and text.startswith("#!/bin/bash\n")
                  and "readlink -f" in text and 'ARDOUR_DLL_PATH="$base/lib/ardour9"' in text
                  and 'ARDOUR_DATA_PATH="$base/share/ardour9"' in text
                  and 'ARDOUR_CONFIG_PATH="$base/etc/ardour9"' in text
                  and '"$@"' in text, "invalid_launcher")
        check(b'exec "$ARDOUR_DLL_PATH/luasession" "$@"' in self.contents[LAUNCH[1]] and
              b'exec "$ARDOUR_DLL_PATH/utils/${0##*/}" "$@"' in self.contents[LAUNCH[2]],
              "invalid_tool_launcher")
        gui = re.findall(rb'exec "\$ARDOUR_DLL_PATH/(ardour-9(?:\.\d+)+)" "\$@"', self.contents["start.sh"])
        check(len(gui) == 1, "invalid_gui_target")
        main = LIB + gui[0].decode("ascii")
        check([n for n in self.files if re.fullmatch(LIB + r"ardour-9(?:\.\d+)+", n)] == [main],
              "ambiguous_gui_version")
        for name in [main, LIB + "luasession", *(LIB + "utils/" + t for t in TOOLS)]:
            check(name in self.needed and self.files[name]["mode"] & 0o111, "invalid_executable")
        self.stats["application"] = gui[0].decode("ascii")
        for name, ref in self.ttl_refs:
            dest = local_ref(posixpath.dirname(name), ref)
            if not dest.startswith(LV2 + name[len(LV2):].split("/")[0] + "/") or dest not in self.files:
                self.issue("invalid_lv2_reference", name)

    def dependencies(self):
        lines = self.contents[DEPS].decode("utf-8").splitlines()
        check(len(lines) >= 3 and "Linux x86_64" in lines[0], "invalid_dependency_manifest")
        declared = set(lines[3:])
        check(all(SONAME.fullmatch(s) for s in declared), "invalid_soname")
        native = {k: v for k, v in self.needed.items() if k.startswith(LIB)}
        check(lines[1].startswith(f"Checked {len(native)} native ELF files "), "elf_count_mismatch")
        internal = {PurePosixPath(k).name for k in self.files if posixpath.dirname(k) == LIB[:-1]
                    and self.resolve(k) in native}
        direct = set().union(*native.values()) - internal
        # The GNU interpreter often has no '=>' line in ld-linux --list.
        for lib in sorted(direct - declared - {"ld-linux-x86-64.so.2"}):
            self.issue("undeclared_dependency", lib)
        for lib in sorted(declared | direct):
            if not any((Path(p) / lib).is_file() for p in HOST):
                self.issue("missing_host_library", lib)
        self.stats.update(native_elf=len(native), direct_external=len(direct), declared_external=len(declared))

    def component_files(self, index, runtime):
        """Reconcile the inner inventory with the final paths, not the staging directory."""
        check(isinstance(index, dict) and index, "missing_component_inventory")
        seen = set()
        for key, entry in index.items():
            check(relative(key), "bad_component_path")
            path = key
            if not runtime and key.startswith("lib/lv2/"):
                path = LV2 + key[len("lib/lv2/"):]
            prefixes = ("runtime/", DOC + "notices/", DOC + "sources/") if runtime else (LV2, DOC + "licenses/")
            check(path.startswith(prefixes) and path not in seen and path not in self.links, "bad_component_scope")
            seen.add(path)
            check(isinstance(entry, dict) and set(entry) == ({"sha256", "size", "mode"} if runtime else
                                                            {"sha256", "size"}), "bad_component_inventory")
            if path not in self.files or any(self.files[path][k] != v for k, v in entry.items()):
                self.issue("component_hash_size_or_mode", path if path in self.files else "<missing>")
        return seen

    def lv2(self, required):
        names = {path[len(LV2):].split("/")[0] for path in self.files if path.startswith(LV2)}
        extras = names - FACTORY_LV2
        for name in names:
            check(LV2 + name + "/manifest.ttl" in self.files, "missing_ttl")
        if LINFO not in self.contents:
            check(not required and not extras, "missing_lv2_manifest")
            return
        data = json.loads(self.contents[LINFO], object_pairs_hook=pairs)
        check(data["schema"] == 1 and data["lv2_path"] == "lib/lv2", "bad_lv2_schema")
        index = self.component_files(data["files"], False)
        packs = data["bundles"]
        check("lsp-plugins.lv2" in packs and packs.keys() == extras, "unexpected_lv2_bundle")
        plugins = set()
        for name, pack in packs.items():
            check(re.fullmatch(r"[\w.+-]+\.lv2", name), "bad_lv2_bundle")
            prefix = LV2 + name + "/"
            check(prefix + "manifest.ttl" in index, "missing_ttl")
            actual = {f for f in self.files if f.startswith(prefix)}
            check(actual == {f for f in index if f.startswith(prefix)}, "lv2_content_mismatch")
            check(pack["plugins"] and not plugins.intersection(pack["plugins"]), "duplicate_plugin_uri")
            plugins.update(pack["plugins"])
            check(pack["binaries"] and all(
                self.needed.get(prefix + k) == set(v["needed"]) for k, v in pack["binaries"].items()
            ), "lv2_binary_mismatch")
            for paths in pack["interfaces"].values():
                check(all(prefix + key in index for key in paths), "missing_lv2_ui")
            if not pack["interfaces"]:
                self.issue("no_packaged_lv2_ui", name, "warning")
            if not pack.get("source_included") or not pack.get("mtree_verified"):
                self.issue("unverified_plugin_source", name, "release")
        check(len(plugins) == data["plugins"], "lv2_count_mismatch")
        self.stats.update(lv2_bundles=sorted(packs), lv2_plugins=len(plugins),
                          lv2_publication_blockers=len(data.get("publication_blockers", [])))
        if data.get("publication_ready") is not True or data.get("publication_blockers"):
            self.issue("lv2_publication_blocked", LINFO, "release")

    def runtime(self, required):
        if RINFO not in self.contents:
            check(not required and "runtime" not in self.dirs and RINFO + ".sha256" not in self.files,
                  "missing_runtime_manifest")
            return
        expected = self.files[RINFO]["sha256"] + "  runtime.json\n"
        check(self.contents.get(RINFO + ".sha256") == expected.encode(), "runtime_manifest_hash")
        data = json.loads(self.contents[RINFO], object_pairs_hook=pairs)
        check(data["schema"] == 1 and data["platform"] == "linux-x86_64", "bad_runtime_schema")
        index = self.component_files(data["files"], True)
        check(index == {k for k in self.files if k.startswith(
            ("runtime/", DOC + "sources/", DOC + "notices/"))}, "runtime_content_mismatch")
        components = data["components"]
        check(components.keys() <= RUNTIME.keys() and {
            path.split("/")[1] for path in self.dirs if path.startswith("runtime/") and path.count("/") == 1
        } == components.keys(), "unknown_runtime_component")
        missing = sorted(RUNTIME.keys() - components.keys())
        check(missing == data["missing"], "runtime_status_mismatch")
        for name, info in components.items():
            prefix = "runtime/" + name + "/"
            check(info["path"] == prefix[:-1] and info["version"] and all(
                prefix + key in index for key in RUNTIME[name]), "runtime_incomplete_component")
            for key in RUNTIME[name]:
                item = prefix + key
                if key.startswith("bin/") or key.endswith(".so"):
                    check(item in self.needed, "runtime_elf_missing")
                if key.startswith("bin/") or key == "yabridge-host.exe":
                    check(self.files[item]["mode"] & 0o111, "runtime_not_executable")
            if name == "yabridge" and self.wine_wrapper:
                check(prefix + "yabridge-host.exe.so" in self.needed, "runtime_wrapper_without_host")
            declared = set(info["host_sonames"])
            check(all(SONAME.fullmatch(lib) for lib in declared), "invalid_runtime_soname")
            native = {k: v for k, v in self.needed.items() if k.startswith(prefix)}
            direct = set().union(*native.values()) - {posixpath.basename(k) for k in native}
            for lib in sorted(direct - declared):
                self.issue("undeclared_runtime_dependency", lib)
            for lib in sorted(declared):
                if not any((Path(p) / lib).is_file() for p in HOST):
                    self.issue("runtime_dependency_missing", lib, "error" if required else "warning")
        absent = data["missing_host_libraries"] or data["missing_host_abi"]
        check(data["complete"] is (not (missing or absent or data["missing_materials"])),
              "runtime_status_mismatch")
        self.stats.update(runtime_components=sorted(components), missing_runtime=missing,
                          runtime_missing_materials=len(data["missing_materials"]))
        if missing or absent:
            self.issue("runtime_partial", RINFO, "error" if required else "warning")
        if not data["complete"]:
            self.issue("runtime_publication_blocked", RINFO, "release")

    def audit(self, root, require_lv2=False, require_runtime=False, manifest_sha256=None):
        def walk():
            fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                self.visit(fd)
            finally:
                os.close(fd)

        self.guard("root", walk)
        self.guard(SUMS, self.inventory)
        if manifest_sha256 and self.stats.get("manifest_sha256") != manifest_sha256:
            self.issue("unexpected_manifest_digest", SUMS)
        self.guard("core", self.core)
        self.guard(DEPS, self.dependencies)
        self.guard(LINFO, lambda: self.lv2(require_lv2))
        self.guard(RINFO, lambda: self.runtime(require_runtime))
        self.issue("source_correspondence_not_confirmed", "core", "release")
        self.issue("manifest_authenticity_not_confirmed", SUMS, "release")
        counts = Counter(level for level, _, _ in self.issues)
        return {
            "schema": 1, "local": not counts["error"],
            "redistributable": not counts["error"] and not counts["release"],
            "stats": self.stats, "counts": dict(counts), "unverified": UNVERIFIED,
            "findings": [dict(level=level, code=code, location=loc)
                         for level, code, loc in sorted(self.issues)],
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("directory", type=Path, help="assembled Linux Studio directory")
    parser.add_argument("--mode", choices=("local", "redistributable"), default="local")
    parser.add_argument("--json", action="store_true", help="machine-readable report on stdout")
    parser.add_argument("--require-lv2", action="store_true", help="require the optional LV2 pack")
    parser.add_argument("--require-runtime", action="store_true", help="require all four runtime components")
    parser.add_argument("--manifest-sha256", help="compare SHA256SUMS with a separately retained digest")
    args = parser.parse_args()
    if args.manifest_sha256 is not None and not HEX.fullmatch(args.manifest_sha256):
        parser.error("--manifest-sha256 expects a lowercase SHA-256 digest")
    result = Auditor().audit(args.directory, args.require_lv2, args.require_runtime, args.manifest_sha256)
    if args.json:
        print(json.dumps(result, indent=2, sort_keys=True, ensure_ascii=False))
    else:
        for mode in ("local", "redistributable"):
            print(mode, "PASS" if result[mode] else "BLOCKED")
        print(json.dumps(result["stats"], sort_keys=True))
        for item in result["findings"]:
            print(item["level"], item["code"], item["location"])
        for note in result["unverified"]:
            print("unverified", note)
    return 0 if result[args.mode] else 1


if __name__ == "__main__":
    sys.exit(main())
