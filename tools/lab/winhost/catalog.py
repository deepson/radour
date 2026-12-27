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


def runtime(prefix):
    wine.platform_check()
    wine.require(not prefix.is_relative_to(ROOT), "Префикс должен быть вне установки")
    wine.outside_prefixes(prefix)
    return wine.runtime(argparse.Namespace(root=ROOT, prefix=prefix, wine=None, proton=None, loader=None))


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


def review_key(prefix, targets):
    """Bind the GPUI confirmation to the directory listing, without starting Wine."""
    data = [str(prefix)]
    for path, kind in sorted(targets.items()):
        s = Path(path).stat()
        data.append([path, kind, s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns])
    return hashlib.sha256(json.dumps(data).encode()).hexdigest()


def activate(data, prefix, targets, *, retry_failed=False, review=None):
    selected = runtime(prefix)
    check_host(ROOT)
    marker = wine.prefix_check(prefix)
    if marker:
        wine.require(marker["wine"] == str(selected.loader), "Префикс создан с другим Wine")
    loader = ROOT / "runtime/wine/bin/wine"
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
        if review and review_key(prefix, targets) != review:
            raise ValueError("Список VST изменился. Повторите поиск перед активацией.")
        info = dict(provider="dawlab-1", root=str(ROOT), wine=str(loader), prefix=str(prefix),
                    profile=str(profile), targets=sorted(targets), scan=dirs, environment=env)
        windows_index.publish(profile/"profile.json", info)
        plan = dict(info, sha256=wine.digest(profile/"profile.json"))

        def verified():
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
    if args.exe:
        check_host(ROOT)
        check = functools.partial(compat_check.require_compatible, bridge_check=check_host)
        cmd, env, cwd = installer.plan(ROOT, args.exe, None, args.prefix, os.environ,
            prepare_default=args.prepare_default, dxvk=args.dxvk, vkd3d=args.vkd3d,
            preflight=check, runtime_check=libraries)
        os.chdir(cwd)
        os.execve(cmd[0], cmd, env)
    targets = scan.discover(prefix)[1]
    storage = scan.storage(data, ROOT, prefix, ROOT/"runtime/wine/bin/wine")
    if args.sync:
        result = activate(data, prefix, targets, retry_failed=args.retry_failed, review=args.review)
    else:
        # Discovery never starts Wine or a scanner. The last report only
        # suggests a separate, explicit retry gesture for this prefix.
        previous = windows_index.previous(storage)
        failed = [p for p in targets if previous.get(p, {}).get("quarantined") is True]
        result = dict(quarantined=len(failed), review=review_key(prefix, targets))
    if args.details:
        result["files"] = windows_index.listing(prefix, targets, windows_index.previous(storage))
    print(json.dumps(dict(ok=True, activated=args.sync, prefix=str(prefix),
                          candidates=len(targets), **result)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.TimeoutExpired, wine.Problem) as e:
        print(str(e), file=sys.stderr)
        print(json.dumps(dict(ok=False, error=str(e))))
        sys.exit(1)
