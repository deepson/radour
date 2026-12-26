# SPDX-License-Identifier: GPL-3.0-or-later
"""Static checks against a specific Freedesktop Platform tree. Never use ldd or dlopen."""

import configparser
import hashlib
import re
import subprocess

from eq10q import ARCH, RUNTIME, require
from prepare import check_elf


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(chunk)
    return value.hexdigest()


def elf(path, *opts):
    check_elf(path)
    return subprocess.check_output(["readelf", "-W", "-d", *opts, path],
                                   text=True, env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"})


def needed(text):
    libs = sorted(re.findall(r"\(NEEDED\).*?\[(.*?)\]", text))
    require(all(re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.+-]*\.so(?:\.\d+)*", n) for n in libs),
            "Непереносимый DT_NEEDED")
    return libs


class Platform:
    def __init__(self, root):
        data = configparser.ConfigParser(interpolation=None)
        data.read(root / "metadata")
        require(data["Runtime"]["runtime"] == RUNTIME, f"Нужна {RUNTIME}")
        self.files = root / "files"
        self.lib = self.files / "lib" / f"{ARCH}-linux-gnu"
        require(not self.files.is_symlink() and self.lib.is_dir()
                and self.lib.resolve().is_relative_to(self.files), "Неверный каталог платформы")
        self.providers = {}
        self.exports = {}
        self.versions = {}

    def path(self, name):
        require(re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.+-]*\.so(?:\.\d+)*", name),
                "Недопустимый SONAME")
        target = (self.lib / name).resolve()
        require(target.is_relative_to(self.files), f"Библиотека вне платформы: {name}")
        return target

    def provider(self, name):
        if name in self.providers:
            return
        path = self.path(name)
        if not path.is_file():
            raise ValueError(f"Нет библиотеки платформы {name}")
        text = elf(path, "-V", "--dyn-syms")
        require(re.findall(r"\(SONAME\).*?\[(.*?)\]", text) == [name], f"SONAME {name}")
        self.providers[name] = {"sha256": digest(path), "needed": needed(text)}
        definitions = text.partition("Version needs section")[0]
        self.versions[name] = set(re.findall(r"\bName: (\S+)", definitions))
        symbols = set()
        for symbol in re.findall(r"\b(?:GLOBAL|WEAK)\s+(?:DEFAULT|PROTECTED)\s+\d+\s+(\S+)", text):
            symbols.add(symbol.replace("@@", "@"))
            if "@@" in symbol:
                symbols.add(symbol.split("@")[0])
        self.exports[name] = symbols

    def audit(self, path, declared, entry, *, defer_fluidsynth=False):
        text = elf(path, "-V", "--dyn-syms")
        require(not re.search(r"\((?:RPATH|RUNPATH|AUDIT|DEPAUDIT|FILTER|AUXILIARY)\)", text),
                f"Перенаправление загрузчика в {path.name}")
        require(re.search(r"\bFUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+" + entry + "$", text, re.M),
                f"Нет {entry} в {path.name}")
        direct = needed(text)
        require(direct == declared["needed"], f"Опись DT_NEEDED расходится для {path.name}")
        pending = direct.copy()
        if defer_fluidsynth:
            # Only for a blocked Calf draft. Transitive and versioned imports remain mandatory.
            require(path.name == "calf.so" and "libfluidsynth.so.3" in direct
                    and not self.path("libfluidsynth.so.3").exists(), "Ожидался отсутствующий FluidSynth")
            pending.remove("libfluidsynth.so.3")
        seen = set()
        while pending:
            name = pending.pop()
            if name in seen:
                continue
            self.provider(name)
            seen.add(name)
            pending.extend(self.providers[name]["needed"])
        needs = text.partition("Version needs section")[2]
        for name, body in re.findall(r"File:\s+(\S+)(.*?)(?=File:|\Z)", needs, re.S):
            tags = set(re.findall(r"Name:\s+(\S+)", body))
            require(name in seen and name in direct and tags <= self.versions[name], f"Несовместимые версии {name}")
        imports = set(re.findall(r"\bGLOBAL\s+DEFAULT\s+UND\s+(\S+)", text))
        missing = imports.difference(*(self.exports[n] for n in seen))
        if defer_fluidsynth:
            require(missing and all(re.fullmatch(r"(?:(?:new|delete)_)?fluid_[a-z0-9_]+", n) for n in missing),
                    "Неизвестные символы Calf")
            return {"needed": direct, "closure": sorted(seen), "entry": entry, "unresolved": sorted(missing)}
        require(not missing, f"Нет символов {path.name}: {sorted(missing)}")
        return {"needed": direct, "closure": sorted(seen), "entry": entry}


def parent_dependencies(lib, platform):
    # Direct imports of the editor and libardour only. Additional modules need their own audit.
    main, = [f for f in lib.glob("ardour-9.*") if re.fullmatch(r"ardour-9\.[0-9.]+", f.name)]
    core, = [f for f in lib.glob("libardour.so.*") if not f.is_symlink()]
    missing = {}
    for file in (main, core):
        require(not file.is_symlink(), "Ссылка вместо исполняемого файла")
        for name in needed(elf(file)):
            if not (lib / name).is_file() and not platform.path(name).is_file():
                missing.setdefault(name, []).append(file.name)
    return {"checked": {f.name: digest(f) for f in (main, core)}, "missing_direct": missing,
            "launch_verified": False}
