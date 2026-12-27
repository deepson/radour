# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-15. Invoked only by the explicit GPUI profile activation gesture."""
from contextlib import contextmanager, suppress
import fcntl
import hashlib
import json
import logging
import os
from pathlib import Path
import signal
import stat
import subprocess as sp
import tempfile
import xml.etree.ElementTree as ET

SCAN_SECONDS = 45
REPORT_LIMIT = 16 * 1024 * 1024


class Rejected(ValueError):
    """A scanner process failed for this input, not a catalog policy error."""


def previous(base):
    """A report can suppress another scan. It cannot grant an activation."""
    path = base/"scan-results.json"
    if not os.path.lexists(path):
        return {}
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        info = os.fstat(stream.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                or info.st_mode & 0o077 or info.st_size > REPORT_LIMIT):
            raise ValueError("Нужен личный файл отчёта сканера")
        data = json.loads(stream.read(REPORT_LIMIT+1))
    if not isinstance(data, dict) or data.get("schema") != 1 or not isinstance(data.get("files"), dict):
        raise ValueError("Повреждён отчёт сканера")
    if any(not isinstance(row, dict) for row in data["files"].values()):
        raise ValueError("Повреждена запись сканера")
    return data["files"]


def fingerprint(path):
    # Do not let a same-size in-place update inherit an earlier quarantine.
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def candidate(module, v3, targets):
    peer = (module.parents[1]/"x86_64-win"/(module.stem+".vst3")
            if v3 else module.with_suffix(".dll"))
    target = peer.resolve(strict=True)
    if not peer.is_symlink() or str(target) not in targets or not target.is_file():
        raise ValueError("Изменился путь к плагину")
    return target


def issue(err):
    if isinstance(err, sp.TimeoutExpired):
        return f"нет ответа за {SCAN_SECONDS} с"
    return " ".join(str(err).split())[:120]


def listing(prefix, targets, files):
    """Local, display-only rows. Never derive a path to launch from a report."""
    rows = []
    for path in sorted(targets):
        item = files.get(path, {})
        kind = targets[path].upper()
        relative = str(Path(path).relative_to(prefix/"drive_c"))
        detail = "Ещё не проверен"
        reason = item.get("reason")
        if reason:
            tag = "Карантин" if item.get("quarantined") else "Пропущен"
            detail = f"{tag} · {reason}"
        elif item.get("classes"):
            plugins = item["classes"]
            if not isinstance(plugins, list) or not isinstance(plugins[0], dict):
                raise ValueError("Повреждено описание класса")
            info = plugins[0]
            detail = " · ".join(str(info.get(k)) for k in ("vendor", "name", "version") if info.get(k))
            detail = detail or "Проверен"
            if len(plugins) > 1:
                detail += f" · классов {len(plugins)}"
        rows.append(dict(path=relative, title=kind+"  ·  "+" ".join(detail.split())[:360],
                         failed=bool(reason)))
    rows.sort(key=lambda r: not r["failed"])
    return rows


def describe(bin_dir, env, module, v3, cache):
    scanner = bin_dir / ("ardour-vst3-scanner" if v3 else "ardour-vst-scanner")
    path = module.parents[2] if v3 else module
    with tempfile.TemporaryDirectory(dir=cache) as temp:
        with sp.Popen([scanner, "-q", "-f", path], cwd=temp, start_new_session=True,
                      env=dict(env, XDG_CACHE_HOME=temp, LD_LIBRARY_PATH=str(bin_dir)),
                      stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL) as child:
            try:
                code = child.wait(SCAN_SECONDS)
            except sp.TimeoutExpired:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                raise
        found = list(Path(temp).glob("*/vst/*.v?i"))
        if code:
            raise Rejected(f"сигнал {-code}" if code < 0 else f"код сканера {code}")
        if (len(found) != 1 or not found[0].is_file() or found[0].resolve() != found[0]
                or found[0].stat().st_size > 4194304):
            raise Rejected("сканер не вернул корректный кэш")
        root = ET.parse(found[0]).getroot()
        if (root.tag != ("VST3Cache" if v3 else "VST2Cache")
                or root.get("module" if v3 else "binary") != str(module)
                or v3 and root.get("bundle") != str(path)
                or not root.get("dawlab-windows-stat")):
            raise Rejected("не совпадает модуль")
        classes = [dict(id=e.attrib["uid" if v3 else "id"], name=e.get("name", "")[:128],
                        version=e.get("version", "")[:64], vendor=e.get("vendor" if v3 else "creator", "")[:128])
                   for e in root.findall("VST3Info" if v3 else "VST2Info")
                   if v3 or e.get("can_process_replace") == "1"]
        ids = [c["id"] for c in classes]
        if not ids or not all(ids) or len(set(ids)) != len(ids):
            raise Rejected("нет уникальных классов")
        os.replace(found[0], cache / found[0].name)
        return classes, found[0].name


def _discard(path):
    # A cleanup failure must neither hide a rollback error nor report a fully
    # committed profile as unselected.
    try:
        path.unlink(missing_ok=True)
    except OSError as err:
        logging.getLogger(__name__).warning("Не удалось убрать %s: %s", path.name, err.strerror)


@contextmanager
def _staged_json(path, data):
    """Finish the write in the destination directory before moving any pointer."""
    staging = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    name = Path(staging.name)
    try:
        with staging:
            staging.write(json.dumps(data).encode())
            staging.flush()
            os.fsync(staging.fileno())
        yield name
    except BaseException:
        _discard(name)
        raise


def publish(path, data):
    with _staged_json(path, data) as staged:
        os.replace(staged, path)


def _restore_index(index, backup, choice):
    def restore():
        if backup is None:
            index.unlink()
        else:
            os.replace(backup, index)

    try:
        restore()
    except OSError:
        # Metadata changes can also fail on a full filesystem. Release the
        # uncommitted selection if possible, then try the rollback once more.
        with suppress(OSError):
            choice.unlink(missing_ok=True)
        restore()


def publish_profile(index, data, active, selection):
    """Under the selection lock, commit both pointers or restore the old index."""
    with _staged_json(index, data) as pending, _staged_json(active, selection) as choice:
        # Keep the original inode, including its exact contents and permissions.
        # Rollback must not have to allocate and write another JSON file.
        backup = pending.with_name(f".{index.name}.previous-{pending.name}")
        try:
            os.link(index, backup, follow_symlinks=False)
        except FileNotFoundError:
            backup = None
        try:
            os.replace(pending, index)
        except OSError:
            if backup is not None:
                _discard(backup)
            raise
        try:
            os.replace(choice, active)
        except OSError as commit_error:
            try:
                _restore_index(index, backup, choice)
            except OSError as rollback_error:
                # Never remove the only remaining copy if restoration failed.
                hint = (f"Прежний индекс сохранён рядом в {backup.name}."
                        if backup else "Прежнего индекса не было.")
                raise OSError(commit_error.errno,
                              f"Сбой выбора профиля ({commit_error.strerror}), "
                              f"откат индекса не удался ({rollback_error.strerror}). "
                              f"{hint}") from rollback_error
            raise
        if backup is not None:
            _discard(backup)


def selection_path(directory, root):
    return directory / ("gpui-" + hashlib.sha256(os.fsencode(root)).hexdigest() + ".json")


def bundled_index(directory, root, prefix):
    loader = Path(root) / "runtime/wine/bin/wine"
    key = hashlib.sha256(b"\0".join(map(os.fsencode, (root, prefix, loader)))).hexdigest()
    return directory / "scan" / key / "gpui.json"


def existing_keys(active, directory, plan):
    # Favorites, visibility and UI overrides are keyed by class, even across
    # prefixes. Seed from the old default-only index on the first activation.
    if active.exists():
        return json.loads(active.read_bytes())["keys"]
    default = directory / "default/pfx"
    legacy = bundled_index(directory, plan["root"], default)
    return json.loads(legacy.read_bytes())["keys"] if legacy.exists() else {}


def index_profile(bin_dir, env, plan, verified, *, retry_failed=False):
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
        # A pinned render can still refer to another prefix. Do not lose
        # its explicit runtime choice when the active prefix is changed.
        runtimes = json.loads(active.read_bytes()).get("runtimes", {}) if active.exists() else {}
        if not isinstance(runtimes, dict):
            raise ValueError("Повреждён список загрузчиков Wine")
        runtime = runtimes.get(plan["prefix"])
        if runtime is not None and (not plan.get("runtime") or runtime["key"] != index.parent.name):
            raise ValueError("Изменился загрузчик Wine. Повторите поиск")
        if plan.get("runtime"):
            # A second activation could have committed after discovery.
            # Check under the same lock, before running even one scanner.
            if runtime is None and bundled_index(directory, plan["root"], plan["prefix"]).exists():
                raise ValueError("Префикс уже связан с комплектным Wine. Выберите отдельную копию префикса.")
            runtimes[plan["prefix"]] = dict(key=index.parent.name, sha256=plan["sha256"])
        old = {} if retry_failed else previous(index.parent)
        results = {}
        targets = set(plan["targets"])
        seen = set()
        for kind, base in plan["scan"].items():
            for module in sorted(Path(base).rglob("*.so")):
                v3 = kind == "vst3"
                target = candidate(module, v3, targets)
                path = str(target)
                row = results[path] = dict(format=kind, sha256=fingerprint(target))
                prior = old.get(path, {})
                if (prior.get("quarantined") is True and prior.get("format") == kind
                        and prior.get("sha256") == row["sha256"]):
                    row.update(quarantined=True, reason=str(prior.get("reason", "отказ"))[:120])
                    errors.append(f"{module.stem} · карантин · {row['reason']}")
                    continue
                try:
                    classes, name = describe(bin_dir, env, module, v3, cache)
                    ids = [c["id"] for c in classes]
                    staged = dict(keys)
                    for uid in ids:
                        if uid in seen:
                            raise ValueError("повтор идентификатора")
                        if uid not in staged:
                            key = max(staged.values(), default=101) + 1
                            if key > 1023:
                                raise ValueError("достигнут предел 922 идентификаторов")
                            staged[uid] = key
                    keys = staged
                    row.update(classes=classes, quarantined=False)
                    seen.update(ids)
                    modules.append(dict(module=str(module.relative_to(base)), v3=v3, cache=name, ids=ids))
                except (ValueError, KeyError, OSError, sp.TimeoutExpired, ET.ParseError) as err:
                    row.update(reason=issue(err), quarantined=isinstance(
                        err, (Rejected, KeyError, sp.TimeoutExpired, ET.ParseError)))
                    errors.append(f"{module.stem} · {row['reason']}")
        if set(results) != targets:
            raise ValueError("Неполный список модулей")
        if verified()["sha256"] != plan["sha256"]:
            raise ValueError("Профиль изменился во время проверки")
        report = dict(schema=1, files=results)
        if len(json.dumps(report)) > REPORT_LIMIT:
            raise ValueError("Слишком большой отчёт сканера")
        publish(index.parent/"scan-results.json", report)
        if not modules:
            raise ValueError("Нет доступных VST. " + " ".join(errors[:2]))
        selection = dict(prefix=plan["prefix"], keys=keys)
        if runtimes:
            selection["runtimes"] = runtimes
        if len(json.dumps(selection)) > 1048576:
            raise ValueError("Слишком много сохранённых профилей")
        data = dict(provider=plan.get("provider", "legacy"), profile=cache.parent.name,
                    sha256=plan["sha256"], keys=keys, modules=modules)
        publish_profile(index, data, active, selection)
    return dict(count=len(seen), skipped=len(errors), errors=errors[:2],
                quarantined=sum(r["quarantined"] for r in results.values()))
