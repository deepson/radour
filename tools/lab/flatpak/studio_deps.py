#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Статическая сверка ELF коробки и кандидатов сборки с Freedesktop Platform."""

import argparse
from collections import defaultdict
import configparser
import json
from pathlib import Path
import re
import subprocess
import tempfile

from eq10q import ARCH, RUNTIME, regular, require, unique
from prepare import check_elf
from release import BUILTINS, PROVIDERS, LV2
from release_elf import Platform, digest, needed

PLAN = Path(__file__).with_name("studio_deps_sources.json")
NATIVE = "studio"
LOADER = "/lib64/ld-linux-x86-64.so.2"
WINE = "runtime/wine/lib/wine/x86_64-unix"
# Each tuple lists alternatives for one required function.
FORMATS = {"vst3": [("ModuleEntry",), ("ModuleExit",), ("GetPluginFactory",)],
           "vst2": [("VSTPluginMain", "main")], "ladspa": [("ladspa_descriptor",)],
           "lv2": [("lv2_descriptor", "lv2_lib_descriptor")]}
TAG = re.compile(r"Name:\s+(\S+)\s+Flags:.*?\s+Version:\s+(\d+)")
SYMBOL = re.compile(r"^\s*\d+:\s+\S+\s+\S+\s+\S+\s+(GLOBAL|WEAK|UNIQUE)\s+"
                    r"(?:DEFAULT|PROTECTED)\s+(\S+)\s+(\S+)(?:\s+\((\d+)\))?$", re.M)


def inspect(path):
    check_elf(path, (2, 3))
    text = subprocess.check_output(["readelf", "-W", "-l", "-d", "-V", "--dyn-syms", path],
                                   text=True, env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"})
    require(not re.search(r"\((?:AUDIT|DEPAUDIT|FILTER|AUXILIARY)\)", text),
            f"Неподдерживаемая подмена поиска ELF: {path.name}")
    soname = re.findall(r"\(SONAME\).*?\[(.*?)\]", text)
    interp = re.findall(r"Requesting program interpreter:\s+(\S+)\]", text)
    paths = re.findall(r"\(RUNPATH\).*?\[(.*?)\]", text)
    rpath = re.findall(r"\(RPATH\).*?\[(.*?)\]", text)
    obj = {"rpath": rpath[0].split(":") if rpath else [], "sha256": digest(path),
           "soname": soname[0] if soname else None, "needed": needed(text),
           "interpreter": interp[0] if interp else None, "runpath": paths[0].split(":") if paths else [],
           "version_needs": {}, "versioned_imports": {}}
    definitions, _, needs = text.partition("Version needs section")
    versions = set(re.findall(r"\bName: (\S+)", definitions))
    owners = {}
    for provider, block in re.findall(r"File:\s+(\S+)(.*?)(?=File:|\Z)", needs, re.S):
        require(provider in obj["needed"], f"Неизвестный поставщик ABI {provider}")
        tags = TAG.findall(block)
        require(tags, f"Не удалось прочитать версии {provider}")
        obj["version_needs"][provider] = sorted(tag for tag, _ in tags)
        for tag, index in tags:
            owners[index] = provider
    imports, exports = set(), set()
    for bind, index, name, version in SYMBOL.findall(text):
        if index != "UND":
            exports.add(name.replace("@@", "@"))
            if "@@" in name:
                exports.add(name.split("@@")[0])
        elif bind != "WEAK":
            imports.add(name)
            if version:
                obj["versioned_imports"].setdefault(owners[version], []).append(name)
    functions = set(re.findall(r"\bI?FUNC\s+(?:GLOBAL|WEAK)\s+(?:DEFAULT|PROTECTED)\s+\d+\s+(\S+)", text))
    obj["entry_exports"] = sorted({s.split("@@")[0] for s in functions if s.split("@@")[0] in ENTRY_NAMES})
    return obj, versions, imports, exports


def roots(box):
    groups = defaultdict(dict)
    for sub in ("bin", "lib", "runtime/wine", "runtime/yabridge"):
        folder = box / sub
        require(not folder.is_symlink(), f"Внешняя ссылка {sub}")
        for path in sorted(folder.rglob("*")):
            if path.is_symlink() or not path.is_file():
                continue
            with path.open("rb") as stream:
                if stream.read(4) != b"\x7fELF":
                    continue
            name = path.relative_to(box).as_posix()
            scope = NATIVE
            if name.startswith("runtime/"):
                scope, group = "wine", name.split("/")[1]
            elif name.startswith(LV2 + "/"):
                bundle = name.split("/")[3]
                if bundle in BUILTINS:
                    group = "builtin_lv2"
                else:
                    require(bundle in PROVIDERS, f"Неизвестное расширение {bundle}")
                    scope = PROVIDERS[bundle][0]
                    group = "lv2_ui" if name.endswith("ui.so") else "lv2_dsp"
            elif path.name.startswith("ardour-9."):
                group = "editor"
            elif path.name.startswith("libardour.so."):
                group = "engine"
            elif path.name.startswith("libsuil"):
                group = "suil"
            elif path.name.endswith("-scanner"):
                group = "scanner"
            elif path.name == "luasession" or path.name.startswith("hardour-") or "/utils/" in name:
                group = "cli"
            elif path.name.startswith("ardour-") or path.name == "sanityCheck":
                group = "helper"
            else:
                group = path.parent.name if path.parent.name != "ardour9" else "library"
            groups[scope][name] = group
    return groups


def entrypoint(name, group):
    if group == "suil":
        return "suil_wrapper_new" if "x11_in_gtk2" in name else "suil_instance_new"
    return {"lv2_dsp": "lv2_descriptor", "builtin_lv2": "lv2_descriptor", "lv2_ui": "lv2ui_descriptor",
            "backends": "descriptor", "panners": "panner_descriptor", "surfaces": "protocol_descriptor",
            "vamp": "vampGetPluginDescriptor", "engines": "theme_init"}.get(group)


ENTRY_NAMES = {symbol for entries in FORMATS.values() for options in entries for symbol in options}
ENTRY_NAMES.update({"suil_wrapper_new", "suil_instance_new", "lv2ui_descriptor", "descriptor",
                    "panner_descriptor", "protocol_descriptor", "vampGetPluginDescriptor", "theme_init"})


def source_plan(data):
    require(data["schema"] == 1 and data["architecture"] == ARCH and data["platform"] == "org.freedesktop.Platform//26.08", "Неверная платформа")
    providers, built = {}, set()
    for job in data["build"]:
        name = job["project"]
        require(name not in built and set(job["after"]) <= built and job["version_hint"] and job["abi"],
                f"Нарушен порядок сборки {name}")
        built.add(name)
        for lib in job["provides"]:
            require(re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.+-]*\.so(?:\.\d+)*", lib)
                    and lib not in providers, f"Повторный или некорректный SONAME {lib}")
            providers[lib] = name
    return providers


class Audit:
    def __init__(self, box, runtime, stage=None):
        require(ARCH == "x86_64", "Этот профиль рассчитан на Linux x86_64")
        self.platform = Platform(runtime)
        self.box = box
        self.stage = stage
        self.trees = {"box": box, "platform": self.platform.files}
        if stage:
            require(stage != Path("/") and not stage.is_relative_to(Path("/usr"))
                    and not stage.is_relative_to(box) and not stage.is_relative_to(runtime)
                    and not (stage / "lib").is_symlink() and (stage / "lib").is_dir(),
                    "Нужен отдельный префикс сборки с lib")
            self.trees["stage"] = stage
        self.cache = {}
        self.sums = {}
        for line in regular(box, "SHA256SUMS").read_text().splitlines():
            require(re.fullmatch("[a-f0-9]{64}  .+", line) and line[66:] not in self.sums, "Ошибка SHA256SUMS")
            self.sums[line[66:]] = line[:64]

    def read(self, area, path):
        target = path.resolve(strict=True)
        boundary = self.trees[area]
        require(target.is_relative_to(boundary) and target.is_file(), f"Выход за границу {area}")
        key = area + "/" + target.relative_to(boundary).as_posix()
        if key not in self.cache:
            self.cache[key] = inspect(target)
        if area == "box":
            for item in (target, path):
                name = item.relative_to(self.box).as_posix()
                require(self.sums.get(name) == self.cache[key][0]["sha256"], f"Изменён файл {name}")
        return key

    def resolve(self, scope, consumer, name, runpath, rpath):
        platform = self.platform
        if name == LOADER:
            loader = platform.files / "lib64" / Path(name).name
            return self.read("platform", loader) if loader.is_file() else None
        locations = []
        if not runpath:
            for entry in rpath:
                require(consumer.startswith("platform/") and entry.startswith("/usr/lib/"),
                        f"Неподдерживаемый RPATH {consumer}")
                locations.append(("platform", platform.files / entry.removeprefix("/usr/")))
        if scope == "wine":
            locations.append(("box", self.box / WINE))
            if self.stage:
                locations.append(("stage", self.stage / "wine/lib"))
        else:
            locations.append(("box", self.box / "lib/ardour9"))
            if self.stage:
                locations.append(("stage", self.stage / "lib"))
        area, rel = consumer.split("/", 1)
        for entry in runpath:
            if area == "platform" and entry.startswith("/usr/lib/"):
                locations.append(("platform", platform.files / entry.removeprefix("/usr/")))
            elif entry == "$ORIGIN" or entry.startswith("$ORIGIN/"):
                locations.append((area, (self.trees[area] / rel).parent / entry.removeprefix("$ORIGIN").lstrip("/")))
            else:
                raise ValueError(f"Внешний RUNPATH в {consumer}")
        locations.append(("platform", platform.lib))
        for zone, folder in locations:
            require(folder.resolve().is_relative_to(self.trees[zone]), "Каталог поиска вне дерева")
            candidate = folder / name
            if candidate.exists() or candidate.is_symlink():
                if zone == "stage":
                    base = self.stage / ("wine/lib" if scope == "wine" else "lib")
                    require(candidate.resolve().is_relative_to(base), "Выход за границу префикса сборки")
                require(candidate.resolve().is_relative_to(self.trees[zone]), "Выход за границу каталога ELF")
                check_elf(candidate, (3,))
                return self.read(zone, candidate)
        return None

    def graph(self, scope, names, projects):
        area = "plugin" if scope == "plugin" else "box"
        entries = {self.read(area, self.trees[area] / n): group for n, group in names.items()}
        todo, edges, issues, missing = list(entries), {}, [], {}
        private_names = set()
        while todo:
            key = todo.pop()
            if key in edges:
                continue
            obj = self.cache[key][0]
            edges[key] = {}
            needs = list(obj["needed"])
            if obj["interpreter"]:
                require(obj["interpreter"] == LOADER, f"Неизвестный загрузчик {key}")
                needs.append(LOADER)
            for name in needs:
                target = self.resolve(scope, key, name, obj["runpath"], obj["rpath"])
                edges[key][name] = target
                tags = obj["version_needs"].get(name, [])
                syms = obj["versioned_imports"].get(name, [])
                if target is None:
                    stem = Path(name).name.split(".so")[0] + ".so"
                    alternatives = sorted(p.name for p in self.platform.lib.glob(stem + ".*")
                                          if re.fullmatch(re.escape(stem) + r"\.\d+", p.name))
                    gap = missing.setdefault(name, {"project": projects.get(name), "consumers": [],
                                                     "tags": set(), "versioned_symbols": set(),
                                                     "other_platform_names": alternatives, "roots": []})
                    gap["consumers"].append(key)
                    gap["tags"].update(tags)
                    gap["versioned_symbols"].update(syms)
                    continue
                todo.append(target)
                provider, versions, _, exports = self.cache[target]
                if (target.startswith("box/") and not provider["soname"]
                        and Path(target).name == name):
                    private_names.add(name)
                elif name != LOADER and provider["soname"] != name:
                    issues.append({"consumer": key, "provider": target, "expected_soname": name,
                                   "found_soname": provider["soname"]})
                absent = set(tags) - versions
                lost = set(syms) - exports
                if absent or lost:
                    issues.append({"consumer": key, "provider": target, "missing_versions": sorted(absent),
                                   "missing_symbols": sorted(lost)})
                if target.startswith("stage/") and self.platform.path(name).exists():
                    issues.append({"consumer": key, "shadows_platform": name})

        def closure(start):
            pending, seen, gaps = [start], set(), set()
            while pending:
                node = pending.pop()
                if node in seen:
                    continue
                seen.add(node)
                for lib, target in edges[node].items():
                    if target:
                        pending.append(target)
                    else:
                        gaps.add(lib)
            return seen, gaps

        # An unversioned undefined symbol cannot reliably be assigned to one
        # missing SONAME. Keep the actual names per consumer for the next pass.
        owners = defaultdict(set)
        for node in edges:
            for symbol in self.cache[node][3]:
                owners[symbol].add(node)
        unresolved, roots_info = {}, {}
        for node in sorted(edges):
            seen, gaps = closure(node)
            absent = sorted(s for s in self.cache[node][2] if not seen.intersection(owners.get(s, ())))
            if absent:
                unresolved[node] = absent
            if node in entries:
                entry = entrypoint(node, entries[node])
                functions = self.cache[node][0]["entry_exports"]
                checks = FORMATS[entries[node]] if scope == "plugin" else ([(entry,)] if entry else [])
                if entries[node] == "yabridge" and node.endswith(("-vst2.so", "-vst3.so")):
                    checks = FORMATS["vst2" if node.endswith("-vst2.so") else "vst3"]
                for choices in checks:
                    if not set(choices).intersection(functions):
                        issues.append({"consumer": node, "missing_entry": " / ".join(choices)})
                roots_info[node] = {"group": entries[node], "objects": len(seen), "missing": sorted(gaps),
                                    "required_functions": checks}
                for name in gaps:
                    missing[name]["roots"].append(node)
        affected = {issue["consumer"] for issue in issues}
        for node, root in roots_info.items():
            seen, _ = closure(node)
            root["unresolved_objects"] = sorted(seen.intersection(unresolved))
            root["abi_conflicts"] = sorted(seen.intersection(affected))
        for item in missing.values():
            for field in ("tags", "versioned_symbols", "consumers"):
                item[field] = sorted(item[field])
        maxima = {}
        for node in entries:
            for tags in self.cache[node][0]["version_needs"].values():
                for tag in tags:
                    parsed = re.fullmatch(r"(GLIBC|GLIBCXX|CXXABI|GCC)_([0-9.]+)", tag)
                    if parsed:
                        parts = tuple(map(int, parsed[2].split(".")))
                        maxima[parsed[1]] = max(maxima.get(parsed[1], ()), parts)
        return {"roots": roots_info, "edges": edges, "missing": missing, "abi_issues": issues,
                "root_version_maxima": {k: ".".join(map(str, v)) for k, v in maxima.items()},
                "private_files_without_soname": sorted(private_names),
                "unresolved": unresolved, "closed": not (missing or issues or unresolved)}


def analyze(box, runtime, stage=None, plugin=None):
    data = json.loads(PLAN.read_bytes(), object_pairs_hook=unique)
    projects = source_plan(data)
    audit = Audit(box, runtime, stage)
    for name in audit.sums:
        if name.startswith(("lib/", "bin/", "runtime/wine/", "runtime/yabridge/")):
            require(".." not in name.split("/") and (box / name).resolve().is_relative_to(box)
                    and (box / name).is_file(),
                    f"Отсутствует файл из описи: {name}")
    groups = roots(box)
    require(groups.get(NATIVE), "Не найдено ни одного ELF Studio")
    if plugin:
        kind, path = plugin
        require(kind in FORMATS and not path.is_symlink() and path.is_file(), "Нужны формат и обычный файл ELF")
        require(path.resolve().parent != Path("/"), "Нужен отдельный каталог плагина")
        check_elf(path)
        audit.trees["plugin"] = path.resolve().parent
        groups["plugin"] = {path.name: kind}
    results = {scope: audit.graph(scope, names, projects) for scope, names in sorted(groups.items())}
    return {"schema": 1, "runtime": RUNTIME, "input_sha256": digest(box / "SHA256SUMS"),
            "platform_metadata_sha256": digest(runtime / "metadata"),
            "source_plan_sha256": digest(PLAN), "scopes": results,
            "objects": {key: obj for key, (obj, _, _, _) in audit.cache.items()}}


def build_list(report):
    plan = json.loads(PLAN.read_bytes(), object_pairs_hook=unique)
    selected = defaultdict(set)
    uncovered = {}
    requirements, relink = {}, {}
    for scope, result in report["scopes"].items():
        requirements[scope] = {}
        for soname, gap in result["missing"].items():
            if gap["project"]:
                selected[gap["project"]].add(scope)
            else:
                uncovered.setdefault(scope, []).append(soname)
            requirements[scope][soname] = {k: gap[k] for k in ("project", "tags", "versioned_symbols")}
        for issue in result["abi_issues"]:
            if "provider" in issue:
                provider = report["objects"][issue["provider"]]["soname"]
                if provider in plan["relink"]:
                    relink[provider] = plan["relink"][provider]
    for job in reversed(plan["build"]):
        if job["project"] in selected:
            for dep in job["after"]:
                selected[dep].update(selected[job["project"]])
    jobs = [dict(job, scopes=sorted(selected[job["project"]])) for job in plan["build"]
            if job["project"] in selected]
    return {"schema": 1, "runtime": report["runtime"], "input_sha256": report["input_sha256"],
            "source_plan_sha256": report["source_plan_sha256"], "jobs": jobs,
            "relink": relink, "required": requirements, "unmapped": uncovered,
            "binary_sources_verified": False, "launch_verified": False}


def summary(report):
    lines = ["# Статический аудит Studio", "", "Целевая платформа — " + report["runtime"] + ".",
             "Проверка охватывает доступный граф ELF до отсутствующих библиотек. "
             "Код приложений и плагинов не запускался. Имена в скобках указывают на варианты с другими ABI.",
             "Полные связи, версии и символы приведены в graph.json. Порядок сборки приведён в build.json."]
    for scope, item in report["scopes"].items():
        lines += ["", "## " + scope, "", f"Исходных ELF — {len(item['roots'])}. "
                  f"Доступных объектов — {len(item['edges'])}. Недостающих имён — {len(item['missing'])}. "
                  f"Конфликтов ABI — {len(item['abi_issues'])}. "
                  f"Объектов с неразрешёнными импортами — {len(item['unresolved'])}."]
        if item["missing"]:
            lines += ["", "| Библиотека | Проект | Прямые потребители | Затронутые корни | Версии |",
                      "|---|---|---:|---:|---|"]
        for name, info in sorted(item["missing"].items()):
            other = ", ".join(info["other_platform_names"])
            label = name + (f" ({other})" if other else "")
            lines.append(f"| {label} | {info['project'] or 'уточнить'} | {len(info['consumers'])} | "
                         f"{len(info['roots'])} | {', '.join(info['tags']) or '—'} |")
        if item["abi_issues"]:
            lines.append("")
            for issue in item["abi_issues"]:
                detail = issue.get("missing_versions") or issue.get("missing_symbols") or [
                    issue.get("missing_entry") or issue.get("expected_soname") or issue.get("shadows_platform")]
                lines.append("- " + issue["consumer"] + " — " + ", ".join(detail))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path)
    parser.add_argument("platform", type=Path)
    parser.add_argument("--plugin", nargs=2, metavar=("FORMAT", "FILE"),
                        help="Отдельный ELF Linux. Форматы lv2, ladspa, vst2, vst3")
    parser.add_argument("--stage", type=Path, help="Дополнительный префикс сборки из исходников")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--require-closed", action="append", default=[], metavar="SCOPE")
    args = parser.parse_args()
    try:
        box, runtime = args.box.resolve(strict=True), args.platform.resolve(strict=True)
        stage = args.stage.resolve(strict=True) if args.stage else None
        out = args.output
        inputs = [box, runtime] + ([stage] if stage else [])
        require(not out.exists() and not out.is_symlink()
                and not any(out.resolve().is_relative_to(p) for p in inputs), "Нужен новый выходной каталог")
        plugin = (args.plugin[0], Path(args.plugin[1])) if args.plugin else None
        report = analyze(box, runtime, stage, plugin)
        with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
            target = Path(tmp) / "report"
            target.mkdir()
            for filename, data in (("graph.json", report), ("build.json", build_list(report))):
                (target / filename).write_text(json.dumps(data, sort_keys=True, indent=2, ensure_ascii=False) + "\n",
                                              encoding="utf-8")
            (target / "summary.md").write_text(summary(report), encoding="utf-8")
            target.rename(out)
        for scope, item in report["scopes"].items():
            print(scope, "roots", len(item["roots"]), "nodes", len(item["edges"]), "missing", len(item["missing"]),
                  "ABI", len(item["abi_issues"]), "unresolved", len(item["unresolved"]), "closed", item["closed"])
        if any(not report["scopes"].get(key, {}).get("closed") for key in args.require_closed):
            raise SystemExit(1)
    except (OSError, KeyError, TypeError, ValueError, RuntimeError, subprocess.CalledProcessError,
            configparser.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
