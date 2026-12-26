# SPDX-License-Identifier: GPL-3.0-or-later
"""Read ELF metadata only. Never invoke ldd, the dynamic loader or the inspected code."""
from collections import deque
from dataclasses import dataclass
from pathlib import Path
import re
import stat

from elftools.elf.elffile import ELFFile


DEFAULT_DIRS = ("/usr/lib/x86_64-linux-gnu", "/lib/x86_64-linux-gnu", "/usr/lib64",
                "/lib64", "/usr/lib", "/lib", "/usr/lib/pulseaudio", "/usr/lib/x86_64-linux-gnu/pulseaudio")
NAME = re.compile(r"[A-Za-z0-9_+.-]+")
CHECK = {"suil_instance_new", "suil_wrapper_new", "gtk_socket_new", "gdk_x11_display_get_xdisplay",
         "lv2ui_descriptor", "lv2_descriptor"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def member(root, name, *, links=False):
    """Only permit relative, same-directory SONAME aliases in the packaged library directory."""
    path = root
    for part in name.split("/"):
        require(NAME.fullmatch(part) and part not in (".", ".."), "unsafe package path")
        path = path / part
        require(not path.is_symlink() or links and path.parent == root, "unexpected link: " + name)
    if links:
        for _ in range(12):
            if not path.is_symlink():
                break
            target = str(path.readlink())
            require(NAME.fullmatch(target) and target not in (".", ".."), "external alias: " + name)
            path = root / target
        require(not path.is_symlink(), "alias loop: " + name)
    return path


def peaks(tags):
    versions = {}
    for value in tags:
        match = re.fullmatch(r"(GLIBC|GLIBCXX|CXXABI|GCC)_([0-9.]+)", value)
        if match:
            name, number = match.groups()
            versions[name] = max(versions.get(name, ()), tuple(map(int, number.split("."))))
    return {name: ".".join(map(str, number)) for name, number in sorted(versions.items())}


@dataclass
class Info:
    needed: set
    requires: dict
    provides: set
    symbols: set
    paths: bool
    soname: str


def read_elf(path, check_symbols=False):
    require(stat.S_ISREG(path.lstat().st_mode), "not a regular ELF: " + path.name)
    with path.open("rb") as stream:
        elf = ELFFile(stream)
        require(elf.elfclass == 64 and elf.little_endian and elf["e_machine"] == "EM_X86_64"
                and elf["e_type"] in ("ET_DYN", "ET_EXEC"), "wrong ELF target: " + path.name)
        dynamic = elf.get_section_by_name(".dynamic")
        require(dynamic is not None, "no .dynamic: " + path.name)
        needed = {t.needed for t in dynamic.iter_tags("DT_NEEDED")}
        require(all(NAME.fullmatch(s) and s not in (".", "..") for s in needed), "unsafe DT_NEEDED")
        soname = next((t.soname for t in dynamic.iter_tags("DT_SONAME")), "")
        paths = any(t.entry.d_tag in ("DT_RPATH", "DT_RUNPATH") for t in dynamic.iter_tags())
        needs, provided, exported = {}, set(), set()
        section = elf.get_section_by_name(".gnu.version_r")
        if section:
            for dep, versions in section.iter_versions():
                needs[dep.name] = {v.name for v in versions if not v.entry.vna_flags & 2}
        section = elf.get_section_by_name(".gnu.version_d")
        if section:
            for _, versions in section.iter_versions():
                provided.add(next(versions).name)
        if check_symbols:
            symbols = elf.get_section_by_name(".dynsym")
            if symbols:
                exported = {s.name for s in symbols.iter_symbols()
                            if s["st_shndx"] != "SHN_UNDEF" and s["st_info"]["bind"] in ("STB_GLOBAL", "STB_WEAK")
                            and s["st_other"]["visibility"] in ("STV_DEFAULT", "STV_PROTECTED")
                            and s["st_info"]["type"] == "STT_FUNC" and s.name in CHECK}
        return Info(needed, needs, provided, exported, paths, soname)


class Resolver:
    """Compare DT_NEEDED and version nodes against an explicit x86-64 library search model."""
    def __init__(self, studio, system):
        self.lib = member(studio, "lib/ardour9")
        self.system = list(dict.fromkeys(Path(d).resolve(strict=True) for d in system if Path(d).is_dir()))
        require(self.system, "no system library directory")
        self.cache = {}

    def inspect(self, path, symbols=False):
        if (path, symbols) not in self.cache:
            self.cache[path, symbols] = read_elf(path, symbols)
        return self.cache[path, symbols]

    def host(self, name):
        for folder in self.system:
            candidate = folder / name
            if candidate.exists() or candidate.is_symlink():
                target = candidate.resolve(strict=True)
                require(any(target.is_relative_to(d) for d in self.system), "host alias outside search roots: " + name)
                return target
        return None

    def walk(self, roots, *, bundled=True, wine=None):
        queue = deque(roots)
        seen, external, direct, internal, paths = set(), set(), set(), set(), set()
        issues, requires, edges, versions = set(), set(), {}, {}
        while queue:
            path = queue.popleft()
            if path in seen:
                continue
            seen.add(path)
            node = self.inspect(path)
            local = (path.is_relative_to(self.lib) or path in roots
                     or (wine is not None and path.is_relative_to(wine)))
            if node.paths:
                paths.add(path.name)
            if local:
                edges[path.name] = sorted(node.needed)
                versions[path.name] = peaks(set().union(*node.requires.values()))
                for tags in node.requires.values():
                    requires.update(tags)
            for name in sorted(node.needed):
                provider = None
                for folder in ([self.lib] if bundled else []) + ([wine] if wine else []):
                    if (folder / name).is_symlink() or (folder / name).exists():
                        provider = member(folder, name, links=True)
                        internal.add(name)
                        break
                if provider is None:
                    external.add(name)
                    if local:
                        direct.add(name)
                    provider = self.host(name)
                if provider is None or not provider.exists():
                    issues.add(f"missing: {path.name} -> {name}")
                    continue
                lib = self.inspect(provider)
                if lib.soname and lib.soname != name:
                    issues.add(f"unexpected SONAME: {path.name} -> {name}")
                for version in node.requires.get(name, set()) - lib.provides:
                    issues.add(f"missing version: {path.name} -> {name} ({version})")
                queue.append(provider)
        return dict(system=sorted(external), direct=sorted(direct), internal=sorted(internal),
                    requirements=peaks(requires), versions=versions, issues=sorted(issues), path_tags=sorted(paths), edges=edges)
