#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Импортировать EQ10Q из локального набора DAW Lab или сверить файлы расширения."""

import argparse
import configparser
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile

from prepare import APP, HERE, check_elf

ID = APP + ".LV2.EQ10Q"
RECIPE = ID + ".json"
BUNDLE = "sapistaEQv2.lv2"
INDEX = "share/dawlab/lv2.json"
REPORT = "share/dawlab/eq10q.json"
LICENSES = "share/dawlab/licenses"
ARCH = platform.machine()
RUNTIME = f"org.freedesktop.Platform/{ARCH}/26.08"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def unique(pairs):
    require(len(pairs) == len(dict(pairs)), "Повторный ключ в описи")
    return dict(pairs)


def regular(root, name):
    path = root
    for part in name.split("/"):
        require(part not in ("", ".", ".."), f"Недопустимый путь {name}")
        path /= part
        require(not path.is_symlink(), f"Ссылка в наборе {name}")
    require(path.is_file(), f"Нет файла {name}")
    return path


def select(box, payload, pin):
    data = regular(box, INDEX).read_bytes()
    require(pin is None or sha(data) == pin, "Не совпадает SHA-256 описи")
    index = json.loads(data, object_pairs_hook=unique)
    require(index["schema"] == 1 and index["lv2_path"] == "lib/lv2", "Неверная схема LV2")
    meta = index["bundles"][BUNDLE]
    require(meta["package"] == "eq10q" and meta["architecture"] == ARCH
            and not meta["interfaces"] and not meta["materialized_links"], "Нужен нативный EQ10Q без UI")
    require(set(meta["license_documents"]) == {"GPL-2.0-or-later.txt", "GPL-3.0-or-later.txt"}
            and meta["notices"] == ["eq10q/README"], "Изменился состав документов EQ10Q")
    source = f"lib/lv2/{BUNDLE}/"
    regular(box, source + "manifest.ttl")
    names = {p.name for p in (box / source).iterdir()}
    require(names == {k[len(source):] for k in index["files"] if k.startswith(source)}
            and all(re.fullmatch(r"[a-zA-Z0-9_-]+\.(so|ttl)", n) for n in names),
            "Неполный комплект EQ10Q или лишние файлы")
    require({n for n in names if n.endswith(".so")} == set(meta["binaries"]),
            "Изменился список библиотек EQ10Q")
    paths = {source + n: f"lv2/{BUNDLE}/{n}" for n in names}
    for doc in [*meta["license_documents"], *meta["notices"], "NOTICE.txt"]:
        path = f"{LICENSES}/{doc}"
        paths[path] = path

    files = {}
    for src, dst in paths.items():
        content = regular(box, src).read_bytes()
        record = {"size": len(content), "sha256": sha(content)}
        require(record == index["files"][src], f"Размер или SHA-256 не совпадает: {src}")
        dest = payload / dst
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(content)
        files[dst] = record
    return {"schema": 1, "extension": ID, "source_index_sha256": sha(data),
            "source_set": index["set"], "bundle": meta, "files": files,
            "recipe_sha256": sha((HERE / RECIPE).read_bytes()),
            "publication_ready": False, "source_publication_blockers": index["publication_blockers"],
            "source_limitations": index["limitations"]}


def output(*args):
    return subprocess.check_output(args, text=True, env=dict(os.environ, LC_ALL="C"))


def plugin_files(bundle, meta):
    # Parse Turtle with a local base. No dereferencing of RDF links.
    base = bundle.as_uri() + "/"
    mapping = {}
    links = {}
    declarations = {}
    for ttl in sorted(bundle.glob("*.ttl")):
        triples = output("serdi", "-i", "turtle", "-o", "ntriples", ttl, base)
        declarations[ttl.name] = set(re.findall(
            r"^<([^>]+)> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> "
            r"<http://lv2plug.in/ns/lv2core#Plugin> \.$", triples, re.M))
        require("<http://lv2plug.in/ns/extensions/ui#ui>" not in triples, f"Найден UI в {ttl.name}")
        for line in triples.splitlines():
            if "<file:" not in line and "#binary>" not in line and "#seeAlso>" not in line:
                continue
            triple = re.fullmatch(r"<([^>]+)> <([^>]+)> <([^>]+)> \.", line)
            require(triple and triple[3].startswith(base), f"Внешняя ссылка в {ttl.name}")
            uri, predicate, target = triple.groups()
            name = target[len(base):]
            require(uri in meta["plugins"] and uri.startswith("http://eq10q.sourceforge.net/"),
                    f"Неизвестный URI {uri}")
            if predicate == "http://www.w3.org/2000/01/rdf-schema#seeAlso":
                require(ttl.name == "manifest.ttl" and uri not in links, "Лишний seeAlso")
                links[uri] = name
            else:
                require(predicate == "http://lv2plug.in/ns/lv2core#binary" and uri not in mapping
                        and name in meta["binaries"], f"Недопустимый LV2 binary {name}")
                mapping[uri] = {"ttl": ttl.name, "binary": name}
    require(mapping and {k: v["ttl"] for k, v in mapping.items()} == links
            and declarations["manifest.ttl"] == set(links)
            and all(declarations.get(ttl) == {uri} for uri, ttl in links.items())
            and set(links) == set(meta["plugins"]) and len(links) == len(meta["plugins"])
            and set(links.values()) == {p.name for p in bundle.glob("*.ttl")} - {"manifest.ttl"}
            and {v["binary"] for v in mapping.values()} == set(meta["binaries"]),
            "URI, описания и библиотеки EQ10Q не согласованы")
    return mapping


def elf(path, soname=None):
    check_elf(path)
    text = output("readelf", "-W", "-d", "-V", "--dyn-syms", path)
    require(not re.search(r"\((RPATH|RUNPATH|AUDIT|DEPAUDIT|FILTER|AUXILIARY)\)", text),
            f"Встроенный путь или перенаправление в {path.name}")
    needed = sorted(re.findall(r"\(NEEDED\).*?\[(.*?)\]", text))
    require(all(re.fullmatch(r"[A-Za-z0-9_-]+\.so(?:\.\d+)*", n) for n in needed),
            f"Неверная зависимость {path.name}")
    if soname:
        require(re.findall(r"\(SONAME\).*?\[(.*?)\]", text) == [soname], f"SONAME {soname}")
    else:
        require(re.search(r"\bFUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+lv2_descriptor$", text, re.M),
                f"Нет lv2_descriptor в {path.name}")
    definitions, _, needs = text.partition("Version needs section")
    versions = set(re.findall(r"\bName: (\S+)", definitions))
    required = {}
    provider = None
    for line in needs.splitlines():
        if "File: " in line:
            provider = line.split("File: ")[1].split()[0]
            require(provider in needed, f"Неверный поставщик версии {provider}")
            required[provider] = []
        if "Name: " in line:
            require(provider is not None, f"Версия без поставщика в {path.name}")
            required[provider].append(line.split("Name: ")[1].split()[0])
    imports, exports = set(), set()
    for bind, index, symbol in re.findall(r"\b(GLOBAL|WEAK)\s+DEFAULT\s+(\w+)\s+(\S+)", text):
        if index != "UND":
            exports.add(symbol.replace("@@", "@"))
            if "@@" in symbol:
                exports.add(symbol.split("@")[0])
        elif bind == "GLOBAL":
            imports.add(symbol)
    return {"needed": needed, "versions": required}, versions, imports, exports


def dependencies(runtime, bundle, meta, plugins):
    config = configparser.ConfigParser(interpolation=None)
    config.read(runtime / "metadata")
    require(not (runtime / "files").is_symlink(), "Неверный корень платформы")
    require(config["Runtime"]["runtime"] == RUNTIME, f"Нужна платформа {RUNTIME}")
    libdir = runtime / "files/lib" / f"{ARCH}-linux-gnu"
    nodes, versions, imports, exports = {}, {}, {}, {}
    libraries = {}

    def visit(name, file, system):
        if name in nodes:
            return
        nodes[name], versions[name], imports[name], exports[name] = elf(file, name if system else None)
        if system:
            libraries[name] = {"sha256": sha(file.read_bytes()), "required_by": [], "plugins": []}
        else:
            require(nodes[name]["needed"] == meta["binaries"][name]["needed"],
                    f"DT_NEEDED расходится с описью: {name}")
        for needed in nodes[name]["needed"]:
            require(needed not in meta["binaries"], f"Конфликт имён библиотек: {needed}")
            lib = (libdir / needed).resolve(strict=True)
            require(lib.is_relative_to((runtime / "files").resolve()) and lib.is_file(),
                    f"Библиотека вне платформы: {needed}")
            visit(needed, lib, True)
            libraries[needed]["required_by"].append(name)
            missing = set(nodes[name]["versions"].get(needed, [])) - versions[needed]
            require(not missing, f"{name} требует {needed} {sorted(missing)}")

    for name in sorted(meta["binaries"]):
        visit(name, bundle / name, False)
    for uri, info in sorted(plugins.items()):
        binary = info["binary"]
        queue = nodes[binary]["needed"].copy()
        seen = set()
        while queue:
            name = queue.pop()
            if name not in seen:
                seen.add(name)
                libraries[name]["plugins"].append(uri)
                queue.extend(nodes[name]["needed"])
        missing = imports[binary].difference(*(exports[n] for n in seen))
        require(not missing, f"Платформа не предоставляет символы для {binary}: {sorted(missing)}")
    return {"runtime": RUNTIME, "objects": nodes, "libraries": libraries}


def generate(box, runtime, context, pin=None):
    payload = context / "payload"
    report = select(box, payload, pin)
    bundle = payload / "lv2" / BUNDLE
    report["plugins"] = plugin_files(bundle, report["bundle"])
    report["dependencies"] = dependencies(runtime, bundle, report["bundle"], report["plugins"])
    (payload / REPORT).write_text(json.dumps(report, sort_keys=True, indent=2) + "\n")
    shutil.copyfile(HERE / RECIPE, context / RECIPE)
    return report


def verify(expected, files):
    require(files.is_dir() and not files.is_symlink(), "Неверный корень расширения")
    paths = {p.relative_to(expected) for p in expected.rglob("*")}
    actual = {p.relative_to(files) for p in files.rglob("*")}
    require(paths <= actual <= paths | {Path("manifest.json"), Path(".ref")},
            "Лишние или отсутствующие пути расширения")
    for rel in actual:
        file = files / rel
        require(not file.is_symlink(), f"Ссылка в расширении: {rel}")
        if (expected / rel).is_dir():
            require(file.is_dir(), f"Нужен каталог: {rel}")
        else:
            require(file.is_file() and (rel not in paths or file.read_bytes() == (expected / rel).read_bytes()),
                    f"Файл изменён: {rel}")


def check_app(app, report):
    # The Studio launcher searches both directories before the platform loader.
    require((app / "bin/dawlab-studio").read_bytes() == (HERE / "dawlab-studio").read_bytes(),
            "У приложения другая оболочка")
    for name in report["dependencies"]["libraries"]:
        for folder in ("lib", "lib/ardour9"):
            path = app / folder / name
            require(not path.exists() and not path.is_symlink(),
                    f"Приложение перекрывает библиотеку платформы: {path}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path)
    parser.add_argument("platform", type=Path)
    parser.add_argument("--sha256", help="Ожидаемая SHA-256 исходного lv2.json")
    parser.add_argument("--app-files", type=Path, help="Сверить оболочку и приоритет библиотек в files приложения")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path, help="Новый каталог исходников flatpak-builder")
    mode.add_argument("--verify-files", type=Path, help="Проверить результат сборки без запуска")
    args = parser.parse_args()
    try:
        box = args.box.resolve(strict=True)
        runtime = args.platform.resolve(strict=True)
        out = args.output
        if out:
            roots = [box, runtime]
            if args.app_files:
                roots.append(args.app_files.resolve())
            require(not out.exists() and not out.is_symlink()
                    and not any(out.resolve().is_relative_to(root) for root in roots),
                    "Нужен новый выходной каталог вне исходников и платформы")
        with tempfile.TemporaryDirectory(dir=out.parent if out else None) as temp:
            context = Path(temp).resolve() / "context"
            report = generate(box, runtime, context, args.sha256)
            if args.app_files:
                check_app(args.app_files, report)
            if out:
                context.rename(out)
            else:
                verify(context / "payload", args.verify_files)
            print(ID, report["bundle"]["version"], len(report["plugins"]), "LV2", RUNTIME)
            for name, info in sorted(report["dependencies"]["libraries"].items()):
                print(name, "→", len(info["plugins"]), "LV2")
            print("Публикация заблокирована. См.", REPORT)
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.CalledProcessError,
            configparser.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
