#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read the DAW Lab LV2 inventory and linked Turtle metadata. Never open plugin code."""
import argparse
from collections import Counter, defaultdict
from functools import lru_cache
import json
import os
from pathlib import Path
import re
import stat
import sys
from urllib.parse import unquote

LV2 = "http://lv2plug.in/ns/lv2core#"
UI = "http://lv2plug.in/ns/extensions/ui#"
TYPE = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
SEE = "http://www.w3.org/2000/01/rdf-schema#seeAlso"
NAME = "http://usefulinc.com/ns/doap#name"
INLINE = "http://harrisonconsoles.com/lv2/inlinedisplay#interface"
KX = "http://kxstudio.sf.net/ns/lv2ext/external-ui#Widget"
LIB = "lib/ardour9"
BANK = LIB + "/LV2"
SUIL, YTK, YDK, X11 = "libsuil.so.0", "libytk.so.2", "libydk.so.2", "libsuil_x11_in_gtk2.so"
LABELS = {
    "candidate": "Есть подходящий хост по метаданным",
    "not_declared": "Редактор не объявлен",
    "removed_missing_binary": "Объявление удалено при упаковке из-за отсутствия файла",
    "missing_binary": "Объявленная библиотека UI отсутствует",
    "missing_host": "Отсутствует компонент хоста",
    "incompatible_path": "Несовместимый путь или тип UI",
    "unknown": "Недостаточно данных или есть противоречия",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def safe(path):
    return (isinstance(path, str) and 0 < len(path) <= 4096
            and not re.search(r"[\x00-\x1f\x7f\\:?#]", path)
            and all(part not in ("", ".", "..") for part in path.split("/")))


class Package:
    """Only descend through real directories. Only JSON and TTL need file descriptors."""
    def __init__(self, root):
        self.root = root
        self.remaining = 64 * 1024 * 1024

    def inspect(self, path, *, read=False, soname=False):
        require(safe(path), f"Недопустимый путь {path!r}")
        parts = path.split("/")
        directory = os.O_DIRECTORY | os.O_NOFOLLOW
        fd = os.open(self.root, directory)
        try:
            for part in parts[:-1]:
                child = os.open(part, directory, dir_fd=fd)
                os.close(fd)
                fd = child
            name = parts[-1]
            for _ in range(8):
                mode = os.stat(name, dir_fd=fd, follow_symlinks=False).st_mode
                if not stat.S_ISLNK(mode) or not soname:
                    break
                name = os.readlink(name, dir_fd=fd)
                require(safe(name) and "/" not in name, "Внешняя ссылка хоста")
            require(stat.S_ISREG(mode), f"Ожидался обычный файл {path!r}")
            if not read:
                return "present"
            require(path == "share/dawlab/lv2.json" or name.endswith(".ttl"), "Не манифест")
            with os.fdopen(os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd), "rb") as f:
                limit = min(4 * 1024 * 1024, self.remaining)
                current = os.fstat(f.fileno())
                require(stat.S_ISREG(current.st_mode) and current.st_size <= limit, "Превышен лимит метаданных")
                data = f.read(limit + 1)
            self.remaining = max(0, self.remaining - len(data))
            require(len(data) <= limit, "Превышен лимит метаданных")
            return data.decode("utf-8-sig")
        finally:
            os.close(fd)

    def state(self, path, *, soname=False):
        try:
            return self.inspect(path, soname=soname)
        except FileNotFoundError:
            return "missing"
        except (ValueError, NotADirectoryError):
            return "incompatible"
        except OSError:
            return "unknown"


# Narrow Turtle subset. Keep only top-level named subjects, never ports or comments.
TOKEN = re.compile(
    r'\s+|#[^\n]*|<[^<>\s]*>|"""(?:\\.|(?!""")[^\\])*"""|'
    r'''"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[\[\](),;.]|'''
    r'''[^\s#<>"'\[\](),;.]+(?:\.[^\s#<>"'\[\](),;.]+)*'''
)


def statements(text):
    end = 0
    stack, row = [], []
    for token in TOKEN.finditer(text):
        require(token.start() == end, f"Неподдерживаемая запись TTL, позиция {end}")
        end = token.end()
        word = token[0]
        if word in ("[", "("):
            stack.append("]" if word == "[" else ")")
        elif word in ("]", ")"):
            require(stack and stack.pop() == word, "Несогласованные скобки TTL")
            if not stack:
                row.append("[]")
        elif not stack and not word.isspace() and not word.startswith("#"):
            if word == "." or (len(row) == 2 and row[0].lower() == "prefix"):
                if word != ".":
                    row.append(word)
                require(row, "Пустая запись TTL")
                yield row
                row = []
            else:
                row.append(word)
    require(end == len(text) and not stack and not row, "Оборванный TTL")


def turtle(text, source):
    prefixes = {}
    graph = defaultdict(lambda: defaultdict(set))
    directory = source.rpartition("/")[0]

    def uri(token):
        if token.startswith("<"):
            value = token[1:-1]
            require(re.match(r"^[A-Za-z][\w+.-]*:", value), "Ожидался абсолютный URI")
            return value
        ns, sep, local = token.partition(":")
        require(sep and ns in prefixes, f"Неизвестный префикс {ns!r}")
        return prefixes[ns] + local

    for row in statements(text):
        if row[0].lower() in ("@prefix", "prefix"):
            require(len(row) == 3 and row[1].endswith(":"), "Неверный префикс")
            prefixes[row[1][:-1]] = uri(row[2])
            continue
        subject = uri(row[0])
        i = 1
        while i < len(row):
            verb = TYPE if row[i] == "a" else uri(row[i])
            i += 1
            require(i < len(row) and row[i] != ";", "Нет объекта TTL")
            while i < len(row) and row[i] != ";":
                token = row[i]
                if verb in (LV2 + "binary", UI + "binary", SEE):
                    require(token.startswith("<"), "Ожидался путь в угловых скобках")
                    value = unquote(token[1:-1], errors="strict")
                    if directory and safe(value):
                        value = directory + "/" + value
                elif verb in (TYPE, UI + "ui", LV2 + "requiredFeature", LV2 + "extensionData"):
                    value = uri(token)
                elif verb == NAME and token.startswith('"'):
                    value = token.strip('"')
                else:
                    value = None
                if value is not None:
                    graph[subject][verb].add(value)
                i += 1
                if i < len(row) and (row[i].startswith("@") or row[i].startswith("^^")):
                    i += 1
                if i == len(row) or row[i] == ";":
                    break
                require(row[i] == "," and i + 1 < len(row), "Ожидалась запятая TTL")
                i += 1
            i += 1
    return graph


def route(view, facts, package, folder, host):
    """Match the Linux YTK host in libardour, not an arbitrary system GTK host."""
    types = sorted(facts[TYPE] - {UI + "UI"})
    binaries = sorted(facts[UI + "binary"] | facts[LV2 + "binary"])
    required = sorted(facts[LV2 + "requiredFeature"])
    info = dict(uri=view, types=types, binaries=binaries, required_features=required)

    def result(status, reason):
        return dict(info, status=status, reason=reason)

    if len(binaries) != 1:
        return result("unknown", "ambiguous_or_unspecified_binary")
    binary = binaries[0]
    if not safe(binary):
        return result("incompatible_path", "not_bundle_relative")
    state = package.state(folder + "/" + binary)
    info["file"] = state
    if state != "present":
        return result({"missing": "missing_binary", "incompatible": "incompatible_path"}.get(state, "unknown"),
                      "ui_file_" + state)
    if len(types) != 1:
        return result("unknown", "ambiguous_or_unspecified_type")
    kind = types[0]
    needs = [SUIL, YTK, YDK]
    supported = {"http://lv2plug.in/ns/ext/urid#map"}
    if kind == UI + "X11UI":
        info.update(host="ytk_x11", suil_rank=2)
        needs.append(X11)
        supported.update((UI + "parent", UI + "resize"))
    elif kind in (KX, UI + "external"):
        info.update(host="external", suil_rank=1)
        supported.update((UI + "external", "http://kxstudio.sf.net/ns/lv2ext/external-ui#Host"))
    elif kind == UI + "GtkUI":
        info.update(host="gtk2", suil_rank=1)
    elif kind in {UI + t for t in ("Gtk3UI", "Qt4UI", "Qt5UI", "Qt6UI", "WindowsUI", "CocoaUI")}:
        return result("incompatible_path", "no_linux_ytk_adapter")
    else:
        return result("unknown", "unrecognized_ui_type")

    info["needs"] = needs
    if any(host[item] == "incompatible" for item in needs):
        return result("incompatible_path", "unsafe_host_path")
    if any(host[item] == "missing" for item in needs):
        return result("missing_host", "host_file_missing")
    if any(host[item] != "present" for item in needs):
        return result("unknown", "host_file_unknown")
    if kind == UI + "GtkUI":
        return result("unknown", "gtk2_ytk_abi_unverified")
    if set(required) - supported:
        return result("unknown", "unverified_required_feature")
    return result("candidate", "metadata_and_files_only")


def describe(item, meta, package, folder, host, load):
    plugin = item["uri"]
    docs = {"manifest.ttl": load("manifest.ttl")}
    require(LV2 + "Plugin" in docs["manifest.ttl"].get(plugin, {}).get(TYPE, ()),
            "В manifest.ttl отсутствует тип lv2:Plugin")

    def collect(subject):
        facts = defaultdict(set)
        todo = list(docs)
        for source in todo:
            for key, values in docs[source].get(subject, {}).items():
                facts[key].update(values)
            for path in sorted(facts[SEE] - docs.keys()):
                require(len(docs) < 32, "Слишком много связанных манифестов")
                docs[path] = load(path)
                todo.append(path)
        return facts

    facts = collect(plugin)
    dsp = sorted(facts[LV2 + "binary"])
    item["dsp"] = dsp
    item["dsp_file"] = package.state(folder + "/" + dsp[0]) if len(dsp) == 1 else "unknown"
    item["name"] = min(facts[NAME], default=plugin)
    item["inline_declared"] = INLINE in facts[LV2 + "extensionData"]
    edits = meta.get("ttl_edits", {})
    removed = sorted({edits[name]["missing_ui"] for name in docs if name in edits})
    item["removed_binaries"] = removed
    views = sorted(facts[UI + "ui"])
    routes = [route(view, collect(view), package, folder, host) for view in views]
    item["metadata"] = sorted(docs)
    item["editors"] = routes
    recorded = meta.get("interfaces", {}).get(plugin, [])
    actual = sorted({binary for r in routes for binary in r["binaries"]})
    mismatch = "interfaces" in meta and actual != sorted(set(recorded))
    item["inventory_conflict"] = mismatch
    if not routes:
        if item["dsp_file"] != "present":
            return "unknown", "dsp_unavailable"
        if mismatch:
            return "unknown", "inventory_disagrees"
        if removed:
            if all(safe(path) and package.state(folder + "/" + path) == "missing" for path in removed):
                return "removed_missing_binary", "ttl_edits"
            return "unknown", "stale_ttl_edits"
        return "not_declared", "no_ui_link"

    # libardour tries X11 first. Do not silently substitute another UI on load failure.
    preferred = [r for r in routes if UI + "X11UI" in r["types"]] or routes
    outcomes = {(r["status"], r["reason"]) for r in preferred}
    if len(outcomes) != 1:
        return "unknown", "multiple_ui_routes"
    status, reason = outcomes.pop()
    if status == "candidate":
        if mismatch or removed:
            return "unknown", "inventory_disagrees"
        if item["dsp_file"] != "present":
            return "unknown", "dsp_unavailable"
    return status, reason


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "Повторяющийся ключ JSON")
        result[key] = value
    return result


def inventory(root):
    package = Package(root)
    manifest = json.loads(package.inspect("share/dawlab/lv2.json", read=True), object_pairs_hook=unique)
    require(isinstance(manifest, dict) and type(manifest.get("schema")) is int
            and manifest["schema"] == 1, "Неизвестный формат lv2.json")
    require(type(manifest.get("plugins")) is int and 0 < manifest["plugins"] <= 10000,
            "Неверное число плагинов в lv2.json")
    bundles = manifest.get("bundles")
    require(isinstance(bundles, dict) and bundles, "В lv2.json нет бандлов")
    host = {lib: package.state(LIB + "/" + lib, soname=True) for lib in (SUIL, YTK, YDK, X11)}
    items, summary, seen = [], {}, set()

    for name, meta in sorted(bundles.items()):
        require(safe(name) and "/" not in name and name.endswith(".lv2"), "Некорректное имя бандла")
        require(isinstance(meta, dict) and isinstance(meta.get("plugins"), list) and meta["plugins"],
                f"Нет списка плагинов в {name!r}")
        interfaces = meta.get("interfaces", {})
        edits = meta.get("ttl_edits", {})
        require(isinstance(interfaces, dict) and all(
            isinstance(paths, list) and all(isinstance(p, str) for p in paths) for paths in interfaces.values()
        ), "Некорректный список интерфейсов")
        require(isinstance(edits, dict) and all(
            isinstance(e, dict) and isinstance(e.get("missing_ui"), str) for e in edits.values()
        ), "Некорректная запись об удалённом редакторе")
        folder = BANK + "/" + name

        @lru_cache(maxsize=512)
        def load(source):
            require(safe(source) and source.endswith(".ttl"), f"Недопустимый путь TTL {source!r}")
            return turtle(package.inspect(folder + "/" + source, read=True), source)

        counts = Counter()
        try:
            graph = load("manifest.ttl")
            declared = {uri for uri, facts in graph.items() if LV2 + "Plugin" in facts.get(TYPE, ())}
            problem = None
        except (OSError, ValueError) as error:
            declared, problem = set(), str(error)
        for uri in meta["plugins"]:
            require(isinstance(uri, str) and uri and uri not in seen, "Пустой или повторный URI")
            require(len(seen) < manifest["plugins"], "В индексе больше записей, чем объявлено")
            seen.add(uri)
            item = dict(bundle=name, uri=uri, editors=[], metadata=[], removed_binaries=[],
                        dsp=[], dsp_file="unknown", name=None, inline_declared=None, inventory_conflict=None)
            try:
                require(problem is None, problem)
                status, reason = describe(item, meta, package, folder, host, load)
            except (OSError, ValueError) as error:
                status, reason = "unknown", "unresolved_metadata"
                item["error"] = str(error)
            item.update(status=status, reason=reason)
            items.append(item)
            counts[status] += 1
        unlisted = sorted((declared | interfaces.keys()) - set(meta["plugins"]))
        summary[name] = dict(total=counts.total(), counts=dict(counts), unlisted=unlisted)
    require(manifest.get("plugins") == len(items), "Итог lv2.json расходится со списком URI")
    return dict(schema=1, mode="metadata_only", lv2_path=BANK, source_path=manifest.get("lv2_path"),
                host=host, total=len(items), counts=dict(Counter(i["status"] for i in items)),
                bundles=summary, plugins=sorted(items, key=lambda x: (x["bundle"], x["uri"])))


def report(data):
    print(f"Редакторы LV2 · {data['total']} плагинов · {data['lv2_path']}")
    for name, info in data["bundles"].items():
        print(f"{name} ({info['total']})")
        if info["unlisted"]:
            print(f"  Вне индекса — {len(info['unlisted'])} URI")
        for status, label in LABELS.items():
            if status in info["counts"]:
                print(f"  {info['counts'][status]:4}  {label}")
    routes = Counter(r["host"] for p in data["plugins"] if p["status"] == "candidate" for r in p["editors"]
                     if r["status"] == "candidate")
    if routes["ytk_x11"]:
        print(f"X11UI через Suil в YTK — {routes['ytk_x11']} редакторов")
    if routes["external"]:
        print(f"Внешних редакторов — {routes['external']}")
    if data["counts"].keys() & {"not_declared", "removed_missing_binary", "missing_binary"}:
        print("При отсутствии редактора выберите штатные Generic Controls.")
    print("Компоненты Suil и YTK")
    for lib, state in data["host"].items():
        print("  " + lib + " — " + {"present": "есть", "missing": "нет", "unknown": "неизвестно",
                                    "incompatible": "недопустимый путь"}[state])
    print("Проверены только метаданные и наличие файлов. Загрузка и показ UI не проверялись.")


def main():
    parser = argparse.ArgumentParser(description="Проверка редакторов LV2 без запуска кода плагинов")
    parser.add_argument("package", type=Path, help="корень распакованного DAW Lab для Linux")
    parser.add_argument("--json", action="store_true", help="полный отчёт по URI в JSON")
    parser.add_argument("--strict", action="store_true", help="код 1 при проблемах объявленных UI и неясностях")
    args = parser.parse_args()
    try:
        data = inventory(args.package)
    except (OSError, ValueError, RecursionError) as exc:
        parser.error(str(exc))
    if args.json:
        print(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))
    else:
        report(data)
    problems = data["counts"].keys() - {"candidate", "not_declared", "removed_missing_binary"}
    if args.strict and (problems or any(b["unlisted"] for b in data["bundles"].values())):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
