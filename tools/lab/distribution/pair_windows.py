#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""One-shot Studio launch with two independently scanned VST2 prefixes."""
import argparse
from contextlib import ExitStack
import hashlib
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import xml.etree.ElementTree as ET


def require(test, message):
    if not test:
        raise ValueError(message)


def launcher():
    here = Path(__file__).resolve().parent
    require(here.parts[-2:] == ("lib", "ardour9"), "Используйте помощник из комплекта Studio")
    path = here / "dawlab-launch-windows"
    mode = path.lstat()
    require(stat.S_ISREG(mode.st_mode) and mode.st_uid in (0, os.getuid())
            and not mode.st_mode & 0o6022 and os.access(path, os.X_OK),
            "Проверьте программу dawlab-launch-windows")
    loader = SourceFileLoader("_dawlab_launch", str(path))
    mod = module_from_spec(spec_from_loader(loader.name, loader))
    loader.exec_module(mod)
    return here.parent.parent, mod


def stamp(s):
    # Same identity as DAWLab::vst_stamp. A copied, touched or replaced
    # module or DLL must be scanned again, including within a single second.
    return "/".join(map(str, (s.st_dev, s.st_ino, s.st_size,
                              *divmod(s.st_mtime_ns, 10**9), *divmod(s.st_ctime_ns, 10**9))))


def known_ids(cache, wrapper, target):
    # SHA-1 is the upstream path-to-filename mapping only.
    filename = hashlib.sha1(os.fsencode(wrapper), usedforsecurity=False).hexdigest() + "-x64.v2i"
    source = cache / filename
    prompt = f"Откройте каждый профиль отдельно и пересканируйте VST2 в Studio. Нужен свежий кэш {wrapper.name}"
    require(source.resolve() == source, prompt)
    try:
        info = source.lstat()
    except FileNotFoundError as e:
        raise ValueError(prompt) from e
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o022 and 0 < info.st_size <= 4 * 1024**2, prompt)
    with source.open("rb") as stream:
        raw = stream.read(info.st_size + 1)
    require(len(raw) == info.st_size and "<!" not in raw.decode("utf-8"), prompt)
    tree = ET.fromstring(raw)
    peer = wrapper.with_suffix(".dll")
    current = wrapper.stat()
    require(tree.tag == "VST2Cache" and tree.get("binary") == str(wrapper)
            and tree.get("arch") == "x86_64" and tree.get("version") == "1"
            and tree.get("dawlab-module-stat") == stamp(current)
            and tree.get("dawlab-windows-stat") == stamp(peer.lstat()) + ":" + stamp(target.stat())
            and current.st_mtime_ns // 10**9 <= info.st_mtime_ns // 10**9
            and 0 < len(tree) <= 4096, prompt)
    ids = []
    for fx in tree:
        require(fx.tag == "VST2Info", prompt)
        key = int(fx.get("id", ""))
        require(-(2**31) <= key < 2**32 and key != 0, prompt)
        ids.append(key % 2**32)
    return ids


def select(args, parent, root, module, stack):
    require(len(args.prefix) == 2, "Укажите два параметра --prefix")
    require(not parent.get(module.ORIGINAL), "Закройте активное окружение Windows VST")
    starter = module.executable(root / "start.sh")
    cache = module.absolute(parent.get("XDG_CACHE_HOME") or module.absolute(parent.get("HOME")) / ".cache")
    cache = cache / "dawlab9/vst"
    prefixes = [module.plain(module.absolute(x)) for x in args.prefix]
    require(not any(a.is_relative_to(b) for a, b in (prefixes, prefixes[::-1])),
            "Нужны два отдельных, невложенных префикса")
    summary = {"schema": 1, "root": str(root), "profiles": [], "mode": "paired-vst2"}
    seen = {}
    common, env = None, None
    for prefix in prefixes:
        query = argparse.Namespace(wine=args.wine, prefix=prefix, confirm_sha256=None)
        process, profile = module.prepare(query, parent, root, starter, stack)
        require(set(profile["scan"]) == {"vst2"}, "В парном запуске пока поддерживаются профили только с VST2")
        require(Path(profile["wine"]).name != "proton", "Парный запуск проверен с Wine")
        process.pop("WINEPREFIX")
        runtime = {k: v for k, v in process.items() if k.startswith("WINE")}
        if common is None:
            common, env = runtime, process
        else:
            require(common == runtime, "Нужен один Wine и одинаковые настройки DLL в обоих префиксах")
            env["DAWLAB_WINDOWS_VST2_SECOND"] = profile["scan"]["vst2"]
        folder = Path(profile["scan"]["vst2"])
        require((prefix / "dosdevices").is_dir() and not (prefix / "dosdevices").is_symlink(),
                f"Нужен каталог dosdevices в {prefix}")
        modules = []
        for wrapper in sorted(folder.rglob("*.so")):
            module.plain(wrapper)
            target = wrapper.with_suffix(".dll").resolve(strict=True)
            require(target.is_relative_to(prefix / "drive_c"), f"Цель вне drive_c — {target}")
            # yabridge checks the closest dosdevices marker. A different
            # parent or an inherited group override can reroute this host.
            nearest = next((p for p in target.parents if os.path.lexists(p / "dosdevices")), None)
            require(nearest == prefix, f"Другой вложенный префикс — {nearest}")
            require(not any(os.path.lexists(p / "yabridge.toml") for p in wrapper.parents),
                    "Для парного запуска нужны отдельные хосты без переопределений yabridge.toml")
            ids = known_ids(cache, wrapper, target)
            for key in ids:
                require(key not in seen, f"Повторный VST2 ID {key} у {seen.get(key)} и {target}")
                seen[key] = str(target)
            modules.append({"dll": str(target), "ids": ids})
        require(len(modules) == profile["plugins"] > 0, "Изменился состав профиля")
        summary["profiles"].append({"prefix": str(prefix), "revision": profile["sha256"], "modules": modules})
    summary["runtime"] = common
    summary["sha256"] = hashlib.sha256(json.dumps(summary, sort_keys=True).encode()).hexdigest()
    return summary, env, starter


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--prefix", action="append", required=True)
    parser.add_argument("--wine")
    parser.add_argument("--launch", action="store_true")
    parser.add_argument("--confirm-sha256")
    args = parser.parse_args()
    try:
        root, module = launcher()
        require(args.launch == bool(args.confirm_sha256), "Укажите --launch и --confirm-sha256 вместе")
        with ExitStack() as stack:
            report, env, starter = select(args, os.environ, root, module, stack)
            if args.launch:
                require(args.confirm_sha256 == report["sha256"], "Состав пары изменился. Повторите просмотр.")
                os.execve(starter, [str(starter)], env)
            print(json.dumps({**report, "ok": True, "dry_run": True}, ensure_ascii=False, indent=2))
    except (ValueError, OSError, RuntimeError, ET.ParseError, subprocess.TimeoutExpired) as error:
        print(json.dumps({"ok": False, "error": str(error)}, ensure_ascii=False))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
