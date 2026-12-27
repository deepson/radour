#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-15. Only GPUI's confirmed actions can invoke the local installer or scanner."""
import argparse
import functools
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import uuid

HOST = Path(__file__).resolve().parent
ROOT = HOST.parents[1] / "DAW-Lab-Linux-67"
sys.dont_write_bytecode = True
sys.path.insert(0, str(HOST / "windows"))
import compat_check
import installer
import scan_windows as scan
import windows_index
import windows_vst as wine


def check_host(_root):
    for name in ("dawlab-wine.exe.so", "dawlab-host-vst2.so", "dawlab-host-vst3.so",
                 "dawlab-vst2.so", "dawlab-vst3.so"):
        wine.elf(wine.plain(HOST/name))
    installer.executable(wine.plain(HOST/"dawlab-wine.exe"))
    return True


def runtime(prefix, request=None):
    wine.platform_check()
    wine.require(not prefix.is_relative_to(ROOT), "Префикс должен быть вне установки")
    wine.outside_prefixes(prefix)
    return wine.runtime(argparse.Namespace(root=ROOT, prefix=prefix, command="sync",
        wine=request.wine if request else None, proton=request.proton if request else None, loader=None))


def pin(path, prefix):
    """Only direct, non-privileged, owner-controlled files outside Wine's C drive."""
    path = wine.plain(wine.absolute(str(path)))
    st = path.stat()
    wine.require(not path.is_relative_to(prefix) and st.st_uid in (0, os.getuid())
                 and not st.st_mode & 0o6022 and 0 < st.st_size <= 134217728,
                 f"Проверьте владельца, режим и размер файла {path}")
    return dict(path=str(path), sha256=wine.digest(path))


def external_runtime(args, prefix):
    if not (args.wine or args.proton):
        return None
    selected = runtime(prefix, args)
    binary = selected.loader.parent
    wine.require(binary.name == "bin" and selected.loader.name in ("wine", "wine64")
                 and selected.server.parent == binary and selected.server.name in ("wineserver", "wineserver64"),
                 "Нужны wine или wine64 и wineserver одного комплекта в папке bin")
    root = binary.parent
    wine.require(not root.is_relative_to(prefix) and not prefix.is_relative_to(root),
                 "Выберите отдельные каталоги префикса и загрузчика")
    ntdll = next((base/name for base in (root/"lib64/wine", root/"lib/wine")
                  for name in ("x86_64-unix/ntdll.so", "ntdll.dll.so", "ntdll.so")
                  if (base/name).is_file()), None)
    wine.require(ntdll, "В комплекте не найдена 64-битная библиотека ntdll")
    ntdll = wine.elf(ntdll.resolve(strict=True))
    wine.require(ntdll.is_relative_to(root) and ntdll.name in ("ntdll.so", "ntdll.dll.so"),
                 "Ссылка ntdll выходит за пределы комплекта")
    result = dict(kind="proton" if selected.proton else "wine", loader=pin(selected.loader, prefix),
                  server=pin(selected.server, prefix), ntdll=pin(ntdll, prefix))
    if selected.proton:
        result.update(script=pin(args.proton, prefix), version=pin(prefix.parent/"version", prefix),
                      dll_dirs=selected.proton["dll_dirs"])
    return result


def libraries(root, loader, target, create, dxvk, vkd3d, *, fresh):
    selected = runtime(target)
    wine.require(not fresh and selected.loader == loader.resolve(strict=True), "Проверьте версию Wine")
    if os.path.lexists(target):
        meta = wine.prefix_check(target)
        if not meta:
            wine.require(not create, "Выберите подготовленный DAW Lab префикс")
            return {}
    else:
        wine.require(create, "Выберите существующий префикс")
        args = argparse.Namespace(root=root, prefix=target, dxvk=dxvk, vkd3d=vkd3d, dry_run=False)
        meta = wine.prepare(args, selected)
    wine.require(meta["wine"] == str(selected.loader), "Версия Wine не соответствует префиксу")
    return meta["dlls"]


def module_paths(profile, target, kind):
    # The cache inspector in Studio 67 recognizes this directory layout and
    # tracks the stat of the DLL behind each adapter. No global VST directory.
    base = profile / scan.PRIVATE[kind]
    parent = base / hashlib.sha256(os.fsencode(target.parent)).hexdigest()[:16]
    if kind == "vst2":
        return base, parent/(target.stem+".so"), parent/(target.stem+".dll")
    contents = parent/(target.stem+".vst3")/"Contents"
    return (base, contents/"x86_64-linux"/(target.stem+".so"),
            contents/"x86_64-win"/(target.stem+".vst3"))


def review_key(prefix, targets, external=None):
    """Bind the GPUI confirmation to the directory listing, without starting Wine."""
    data = [str(prefix)]
    if external:
        data.append(external)
    for path, kind in sorted(targets.items()):
        s = Path(path).stat()
        data.append([path, kind, s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns])
    return hashlib.sha256(json.dumps(data).encode()).hexdigest()


def activate(data, prefix, targets, *, retry_failed=False, review=None, request=None, external=None):
    selected = runtime(prefix, request)
    check_host(ROOT)
    marker = wine.prefix_check(prefix)
    if marker:
        wine.require(marker["wine"] == str(selected.loader), "Префикс создан с другим Wine")
    loader = selected.loader if external else ROOT / "runtime/wine/bin/wine"
    base = scan.storage(data, ROOT, prefix, loader)
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    profile = base/("rev-"+uuid.uuid4().hex)
    profile.mkdir(mode=0o700)
    env = selected.environment(prefix, marker["dlls"] if marker else {})
    dirs, stamps = {}, {}
    published = False
    try:
        for path, kind in sorted(targets.items()):
            target = Path(path)
            st = target.stat()
            stamps[target] = (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)
            folder, module, peer = module_paths(profile, target, kind)
            dirs[kind] = str(folder)
            module.parent.mkdir(parents=True, exist_ok=True)
            peer.parent.mkdir(parents=True, exist_ok=True)
            peer.symlink_to(target)
            with (HOST/f"dawlab-host-{kind}.so").open("rb") as src, module.open("xb") as dst:
                shutil.copyfileobj(src, dst)
        if review and review_key(prefix, targets, external) != review:
            raise ValueError("Список VST или загрузчик изменился. Повторите поиск перед активацией.")
        info = dict(provider="dawlab-1", root=str(ROOT), wine=str(loader), prefix=str(prefix),
                    profile=str(profile), targets=sorted(targets), scan=dirs, environment=env)
        if external:
            wine.require(external_runtime(request, prefix) == external, "Комплект Wine изменился")
            info["runtime"] = external
        windows_index.publish(profile/"profile.json", info)
        plan = dict(info, sha256=wine.digest(profile/"profile.json"))

        def verified():
            if external:
                wine.require(external_runtime(request, prefix) == external, "Комплект Wine изменился при проверке")
            scan.require(scan.discover(prefix)[1] == targets, "Состав плагинов изменился")
            scan.wrappers(dirs, targets, targets)
            for path, stamp in stamps.items():
                st = path.stat()
                scan.require((st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns) == stamp,
                             "Плагин изменился во время сканирования")
            for path, kind in targets.items():
                _, module, _ = module_paths(profile, Path(path), kind)
                scan.require(wine.digest(module) == wine.digest(HOST/f"dawlab-host-{kind}.so"),
                             "Изменился модуль сканера")
            return dict(plan, sha256=wine.digest(profile/"profile.json"))

        child = {k: os.environ[k] for k in ("DISPLAY","XAUTHORITY","XDG_RUNTIME_DIR") if k in os.environ}
        child.update(env, HOME=str(profile/"home"), DAWLAB_HOST_DIR=str(HOST),
                     PATH=f"{HOST}:{loader.parent}:/usr/bin:/bin", LC_ALL="C.UTF-8",
                     WINEDEBUG="-all", DAWLAB_WINE_RT="0")
        result = windows_index.index_profile(ROOT/"lib/ardour9", child, plan, verified,
                                             retry_failed=retry_failed)
        published = True
        return result
    finally:
        if not published:
            # Publication of the per-prefix index can precede a failure
            # writing the selected prefix. Never remove a referenced revision.
            pointer = base/"gpui.json"
            if not pointer.exists() or scan.read_json(pointer, 4194304)[0]["profile"] != profile.name:
                shutil.rmtree(profile)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--prefix")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--wine", help="trusted bin/wine or bin/wine64 for an existing prefix")
    selection.add_argument("--proton", help="prepared pfx and Proton layout, launcher never executed")
    op = parser.add_mutually_exclusive_group()
    op.add_argument("--sync", action="store_true")
    parser.add_argument("--retry-failed", action="store_true")
    parser.add_argument("--details", action="store_true")
    parser.add_argument("--review")
    op.add_argument("--exe")
    for flag in ("prepare-default","dxvk","vkd3d"):
        parser.add_argument("--"+flag, action="store_true")
    args = parser.parse_args()
    if args.retry_failed and not args.sync:
        parser.error("--retry-failed requires --sync")
    if args.details and args.exe:
        parser.error("--details cannot install a file")
    if args.review is not None and (not args.sync or not args.review):
        parser.error("--review requires a selection and --sync")
    data = scan.absolute(os.environ.get("XDG_DATA_HOME") or Path.home()/".local/share")
    prefix = scan.plain(scan.absolute(args.prefix or data/"dawlab9/windows/default/pfx"))
    directory = data/"dawlab9/windows"
    active = windows_index.selection_path(directory, ROOT)
    choice = scan.read_json(active, 1048576)[0] if active.exists() else {}
    prior = choice.get("runtimes", {}).get(str(prefix))
    if args.wine is not None or args.proton is not None:
        if args.wine is not None:
            args.wine = scan.absolute(args.wine)
        else:
            args.proton = scan.absolute(args.proton)
        wine.require(args.prefix and prefix != directory/"default/pfx" and not args.exe,
                     "Свой Wine и Proton доступны для поиска в отдельном существующем префиксе")
        wine.require(prior or not windows_index.bundled_index(directory, ROOT, prefix).exists(),
                     "Префикс уже связан с комплектным Wine. Выберите отдельную копию префикса.")
        wine.require(not args.sync or args.review, "Подтвердите выбранный загрузчик после поиска")
    elif prior and (args.exe or args.sync):
        raise ValueError("Для этого префикса выбирался отдельный Wine или Proton. Укажите его перед поиском.")
    if args.exe:
        check_host(ROOT)
        check = functools.partial(compat_check.require_compatible, bridge_check=check_host)
        cmd, env, cwd = installer.plan(ROOT, args.exe, None, args.prefix, os.environ,
            prepare_default=args.prepare_default, dxvk=args.dxvk, vkd3d=args.vkd3d,
            preflight=check, runtime_check=libraries)
        os.chdir(cwd)
        os.execve(cmd[0], cmd, env)
    targets = scan.discover(prefix)[1]
    external = external_runtime(args, prefix)
    loader = Path(external["loader"]["path"]) if external else ROOT/"runtime/wine/bin/wine"
    storage = scan.storage(data, ROOT, prefix, loader)
    if prior and external:
        wine.require(prior["key"] == storage.name,
                     "В этом префиксе уже включён другой загрузчик. Выберите его или отдельную копию префикса.")
    if args.sync:
        result = activate(data, prefix, targets, retry_failed=args.retry_failed, review=args.review,
                          request=args, external=external)
    else:
        # Discovery never starts Wine or a scanner. The last report only
        # suggests a separate, explicit retry gesture for this prefix.
        previous = windows_index.previous(storage)
        failed = [p for p in targets if previous.get(p, {}).get("quarantined") is True]
        result = dict(quarantined=len(failed), review=review_key(prefix, targets, external),
                      needs_runtime=bool(prior and not external))
    if args.details:
        result["files"] = windows_index.listing(prefix, targets, windows_index.previous(storage))
    print(json.dumps(dict(ok=True, activated=args.sync, prefix=str(prefix), runtime=external,
                          candidates=len(targets), **result)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, argparse.ArgumentTypeError,
            subprocess.TimeoutExpired, wine.Problem) as e:
        print(str(e), file=sys.stderr)
        print(json.dumps(dict(ok=False, error=str(e))))
        sys.exit(1)
