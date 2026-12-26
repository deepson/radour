#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Подготовить локальные источники для flatpak-builder без загрузок и запуска Studio."""

import argparse
import configparser
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
APP = "org.dawlab.Studio"
GAIN = APP + ".LV2.Gain"
BUNDLE = Path("lv2") / (APP + ".Gain.lv2")
MACHINE = {"x86_64": 62, "aarch64": 183}


def check_elf(path, types=(3,)):
    """Native little-endian ELF64. Never dlopen the supplied file."""
    with path.open("rb") as stream:
        header = stream.read(20)
    if (len(header) != 20 or header[:7] != b"\x7fELF\x02\x01\x01"
            or struct.unpack_from("<H", header, 16)[0] not in types
            or struct.unpack_from("<H", header, 18)[0] != MACHINE.get(platform.machine())):
        raise ValueError(f"Несовместимый ELF для {platform.machine()}: {path}")


def check_gain(root):
    """Check the staged payload, not the Flatpak metadata or generated debug files."""
    dirs = {BUNDLE.parent, BUNDLE}
    files = {BUNDLE / "gain.so", BUNDLE / "manifest.ttl"}
    optional = {Path("manifest.json"), Path(".ref")}  # builder and deployment metadata
    if root.is_symlink() or not root.is_dir():
        raise ValueError(f"Недопустимый корень: {root}")
    paths = {p.relative_to(root) for p in root.rglob("*")}
    if not (dirs | files) <= paths <= (dirs | files | optional):
        raise ValueError("Ожидается только комплект Gain в lv2/")
    for rel in paths:
        path = root / rel
        if path.is_symlink() or not (path.is_dir() if rel in dirs else path.is_file()):
            raise ValueError(f"Недопустимый путь расширения: {path}")
    if (root / BUNDLE / "manifest.ttl").read_bytes() != (HERE / "manifest.ttl").read_bytes():
        raise ValueError("Изменены URI или описание Gain")
    plugin = root / BUNDLE / "gain.so"
    check_elf(plugin)
    symbols = subprocess.check_output(["readelf", "--dyn-syms", "--wide", plugin],
                                      env=dict(os.environ, LC_ALL="C"), text=True)
    if not re.search(r"\bFUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+lv2_descriptor$", symbols, re.M):
        raise ValueError("Нет точки входа LV2")


def check_build(app, extension):
    """Check Flatpak staging directories after the two local builds."""
    def metadata(directory):
        data = configparser.ConfigParser(interpolation=None)
        data.optionxform = str
        with (directory / "metadata").open() as stream:
            data.read_file(stream)
        return data

    base = metadata(app)
    plugin = metadata(extension)
    arch = platform.machine()
    point = json.loads((HERE / (APP + ".json")).read_text())["add-extensions"][APP + ".LV2"]
    expected = {key: str(val).lower() if isinstance(val, bool) else val for key, val in point.items()}
    if (base["Application"]["name"] != APP or base["Application"]["command"] != "dawlab-studio"
            or base["Application"]["runtime"] != f"org.freedesktop.Platform/{arch}/26.08"
            or dict(base["Extension " + APP + ".LV2"]) != expected
            or set(base["Context"]) != {"sockets"}
            or set(base["Context"]["sockets"].strip(";").split(";")) != {"x11", "pulseaudio"}):
        raise ValueError("Изменились приложение, разрешения или точка расширения")
    if (plugin["Runtime"]["name"] != GAIN
            or plugin["ExtensionOf"]["ref"] != f"app/{APP}/{arch}/26.08"
            or plugin.get("Runtime", "command", fallback=None)
            or plugin.has_section("Context")):
        raise ValueError("Неверная привязка расширения")
    for data in (base, plugin):
        if data.has_section("Environment") or any(section.endswith("Bus Policy") for section in data):
            raise ValueError("Лишние настройки среды или права D-Bus")
    for section in base:
        if section.startswith("Extension ") and section != "Extension " + APP + ".LV2":
            if section != "Extension " + APP + ".Debug" or base[section]["directory"] != "lib/debug":
                raise ValueError("Лишняя точка расширения")
    files = app / "files"
    mount = files / "extensions/LV2"
    if (files.is_symlink() or mount.parent.is_symlink() or mount.is_symlink()
            or not mount.is_dir() or any(mount.iterdir())):
        raise ValueError("Нужна отдельная пустая точка монтирования")
    launcher = files / "bin/dawlab-studio"
    if (launcher.parent.is_symlink() or launcher.is_symlink() or not os.access(launcher, os.X_OK)
            or launcher.read_bytes() != (HERE / "dawlab-studio").read_bytes()):
        raise ValueError("Изменена команда приложения")
    binary = files / "lib/ardour9/dawlab-main"
    if (binary.parent.parent.is_symlink() or binary.parent.is_symlink() or binary.is_symlink()
            or not binary.is_file() or not os.access(binary, os.X_OK)):
        raise ValueError("Неверный путь исполняемого файла")
    check_elf(binary, (2, 3))
    check_gain(extension / "files")


def copy_tree(source, target):
    # A staged prefix may contain SONAME links. Materialize only local file aliases.
    if source.is_symlink() or not source.is_dir():
        raise ValueError(f"Нужен каталог: {source}")
    target.mkdir(parents=True)
    for path in source.rglob("*"):
        dest = target / path.relative_to(source)
        if path.is_symlink():
            if Path(os.readlink(path)).is_absolute() or not path.resolve(strict=True).is_relative_to(source):
                raise ValueError(f"Ссылка за пределы пакета: {path}")
        elif path.is_dir():
            dest.mkdir()
            continue
        if not path.is_file() or path.stat().st_mode & (stat.S_ISUID | stat.S_ISGID):
            raise ValueError(f"Недопустимый объект: {path}")
        with path.open("rb") as stream:
            if stream.read(4) == b"\x7fELF":
                check_elf(path, (2, 3))
        shutil.copy(path, dest)


def studio(prefix, out):
    for rel in ("lib/ardour9", "share/ardour9", "etc/ardour9", "share/locale"):
        source = prefix / rel
        if rel == "share/locale" and not source.exists():
            continue
        if source.parent.is_symlink():
            raise ValueError(f"Нужен обычный каталог: {source.parent}")
        copy_tree(source, out / "studio" / rel)
    lib = out / "studio/lib/ardour9"
    binaries = [p for p in lib.iterdir() if re.fullmatch(r"ardour-9\.[0-9][0-9.a-zA-Z_-]*", p.name)
                and p.is_file() and os.access(p, os.X_OK)]
    if len(binaries) != 1 or (lib / "dawlab-main").exists():
        raise ValueError("Нужен один исполняемый ardour-9.x без готового dawlab-main")
    check_elf(binaries[0], (2, 3))
    binaries[0].rename(lib / "dawlab-main")
    shutil.copy(HERE / "dawlab-studio", out)
    shutil.copy(HERE / (APP + ".json"), out)


def gain(header, out):
    if not header.is_file() or b"LV2_Descriptor" not in header.read_bytes():
        raise ValueError("Нужен локальный заголовок LV2 core")
    shutil.copyfile(header, out / "lv2.h")
    for name in ("gain.c", "manifest.ttl", GAIN + ".json"):
        shutil.copy(HERE / name, out)


def prepare(kind, source, output):
    source = source.resolve(strict=True)
    if output.exists() or output.is_symlink() or output.resolve().is_relative_to(source):
        raise ValueError("Нужен новый выходной каталог вне источника")
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        target = Path(temp) / "context"
        target.mkdir()
        {"app": studio, "gain": gain}[kind](source, target)
        target.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="kind", required=True)
    for kind, arg in [("app", "PREFIX"), ("gain", "LV2_CORE_HEADER")]:
        command = commands.add_parser(kind)
        command.add_argument("source", type=Path, metavar=arg)
        command.add_argument("output", type=Path)
    commands.add_parser("check-gain").add_argument("root", type=Path)
    verify = commands.add_parser("check-build")
    verify.add_argument("app", type=Path)
    verify.add_argument("extension", type=Path)
    args = parser.parse_args()
    try:
        if args.kind == "check-gain":
            check_gain(args.root)
        elif args.kind == "check-build":
            check_build(args.app, args.extension)
        else:
            prepare(args.kind, args.source, args.output)
    except (ValueError, OSError, RuntimeError, KeyError, configparser.Error, subprocess.CalledProcessError) as error:
        parser.error(str(error))
