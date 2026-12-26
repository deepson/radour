# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-15. Invoked only by the explicit GPUI profile activation gesture."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess as sp
import tempfile
import xml.etree.ElementTree as ET


def describe(bin_dir, env, module, v3, cache):
    scanner = bin_dir / ("ardour-vst3-scanner" if v3 else "ardour-vst-scanner")
    path = module.parents[2] if v3 else module
    with tempfile.TemporaryDirectory(dir=cache) as temp:
        with sp.Popen([scanner, "-q", "-f", path], cwd=temp, start_new_session=True,
                      env=dict(env, XDG_CACHE_HOME=temp, LD_LIBRARY_PATH=str(bin_dir)),
                      stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL) as child:
            try:
                code = child.wait(45)
            except sp.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                raise
        found = list(Path(temp).glob("*/vst/*.v?i"))
        if code or len(found) != 1 or found[0].is_symlink() or found[0].stat().st_size > 4194304:
            raise ValueError(f"сканер · {code}")
        root = ET.parse(found[0]).getroot()
        if (root.tag != ("VST3Cache" if v3 else "VST2Cache")
                or root.get("module" if v3 else "binary") != str(module)
                or v3 and root.get("bundle") != str(path)
                or not root.get("dawlab-windows-stat")):
            raise ValueError("не совпадает модуль")
        ids = [e.attrib["uid" if v3 else "id"] for e in root.findall("VST3Info" if v3 else "VST2Info")
               if v3 or e.get("can_process_replace") == "1"]
        if not ids or len(set(ids)) != len(ids):
            raise ValueError("нет уникальных классов")
        os.replace(found[0], cache / found[0].name)
        return ids, found[0].name


def publish(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as staging:
        staging.write(json.dumps(data).encode())
        staging.flush()
        os.fsync(staging.fileno())
    os.replace(staging.name, path)


def selection_path(directory, root):
    return directory / ("gpui-" + hashlib.sha256(os.fsencode(root)).hexdigest() + ".json")


def existing_keys(active, directory, plan):
    # Favorites, visibility and UI overrides are keyed by class, even across
    # prefixes. Seed from the old default-only index on the first activation.
    if active.exists():
        return json.loads(active.read_bytes())["keys"]
    default = directory / "default/pfx"
    key = hashlib.sha256(b"\0".join(map(os.fsencode, (plan["root"], default, plan["wine"])))).hexdigest()
    legacy = directory / "scan" / key / "gpui.json"
    return json.loads(legacy.read_bytes())["keys"] if legacy.exists() else {}


def index_profile(bin_dir, env, plan, verified):
    cache = Path(plan["profile"]) / "gpui"
    cache.mkdir(mode=0o700, exist_ok=True)
    if cache.resolve() != cache or cache.stat().st_mode & 0o077:
        raise ValueError("Нужен закрытый каталог индекса")
    index = cache.parent.parent / "gpui.json"
    modules, errors = [], []
    directory = index.parents[2]
    active = selection_path(directory, plan["root"])
    with active.with_suffix(".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        keys = existing_keys(active, directory, plan)
        seen = set()
        for kind, base in plan["scan"].items():
            for module in sorted(Path(base).rglob("*.so")):
                v3 = kind == "vst3"
                try:
                    ids, name = describe(bin_dir, env, module, v3, cache)
                    for uid in ids:
                        if uid in seen:
                            raise ValueError("повтор идентификатора")
                        if uid not in keys:
                            key = max(keys.values(), default=101) + 1
                            if key > 1023:
                                raise ValueError("достигнут предел 922 идентификаторов")
                            keys[uid] = key
                    seen.update(ids)
                    modules.append(dict(module=str(module.relative_to(base)), v3=v3, cache=name, ids=ids))
                except (ValueError, KeyError, OSError, sp.TimeoutExpired, ET.ParseError) as err:
                    errors.append(f"{module.stem} · {str(err)[:110]}")
        if not modules:
            raise ValueError("Нет доступных VST. " + " ".join(errors[:2]))
        if verified()["sha256"] != plan["sha256"]:
            raise ValueError("Профиль изменился во время проверки")
        publish(index, dict(provider=plan.get("provider", "legacy"), profile=cache.parent.name, sha256=plan["sha256"], keys=keys, modules=modules))
        # Only a successfully indexed profile may become the launch default.
        publish(active, dict(prefix=plan["prefix"], keys=keys))
    return dict(count=len(seen), skipped=len(errors), errors=errors[:2])
