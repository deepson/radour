#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Собрать локальные свидетельства и перечень пробелов для поставленных компонентов."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import re
import tempfile

DATA = "share/dawlab"
LV2 = "lib/ardour9/LV2"
BUILTINS = {"a-comp.lv2", "a-delay.lv2", "a-eq.lv2", "a-exp.lv2", "a-fluidsynth.lv2",
            "a-reverb.lv2", "a-vapor.lv2", "reasonablesynth.lv2"}
RUNTIME = {"wine": "wine-staging", "yabridge": "yabridge", "dxvk": "dxvk-bin"}
EXTERNAL = {"calf.lv2": "calf", "lsp-plugins.lv2": "lsp-plugins-lv2", "sapistaEQv2.lv2": "eq10q"}
BASE = {"lsp-plugins-lv2": "lsp-plugins", "yabridgectl": "yabridge"}
# Standard texts are reference copies. Never infer DXVK's notice from zlib or libpng.
GPL2, GPL3 = "GPL-2.0-or-later", "GPL-3.0-or-later"
TEXTS = {
    "wine-staging": ["LGPL-2.1-or-later"], "yabridge": [GPL3], "yabridgectl": [GPL3],
    "dxvk-bin": [], "lsp-plugins-lv2": [GPL3, "LGPL-3.0-or-later"],
    "calf": [GPL2, "LGPL-2.0-or-later"], "eq10q": [GPL2, GPL3], "ardour-lv2": [],
}
DOCUMENTS = {
    "calf": ["licenses/calf/AUTHORS", "licenses/calf/README.md", "licenses/calf/About.html"],
    "lsp-plugins-lv2": ["licenses/lsp-plugins-lv2/licensing.html"],
    "eq10q": ["licenses/eq10q/README"],
    "ardour-lv2": ["licenses/DAWLab-GPL-3.0.txt", "COPYING"],
}
# Only known public project locators from the input inventories, never a package
# builder, checkout URL, mirror, signed query string or arbitrary desc field.
LOCATORS = {
    "wine-staging": "https://www.wine-staging.com",
    "yabridge": "https://github.com/robbert-vdh/yabridge",
    "yabridgectl": "https://github.com/robbert-vdh/yabridge",
    "dxvk-bin": "https://github.com/doitsujin/dxvk",
    "calf": "https://github.com/calf-studio-gear/calf",
    "lsp-plugins-lv2": "https://github.com/sadko4u/lsp-plugins.git",
    "eq10q": "https://sourceforge.net/projects/eq10q/",
}
SCOPE = {
    "wine-staging": "Wine и точная серия патчей Staging, конфигурация обеих архитектур и сборка загрузчиков.",
    "yabridge": "Мост, загрузчики CLAP/VST2/VST3, Windows-хост, подмодули, SDK и инструкции компоновки.",
    "yabridgectl": "Отдельный пакет CLI из дерева yabridge, зависимости Rust и файл фиксации версий.",
    "dxvk-bin": "Исходники соответствующей сборки DXVK, шейдеры, подмодули и сборка DLL обеих архитектур. "
                "Рецепт бинарного пакета сам по себе недостаточен. Нужен оригинальный текст лицензии DXVK.",
    "lsp-plugins-lv2": "DSP, интерфейсы и модули LSP. Сверить наличие исходников для каждого URI с licensing.html.",
    "calf": "DSP, ресурсы, исходные стили и их изменения. Отдельно проверить происхождение SoundFonts и графики.",
    "eq10q": "DSP и правки TTL для отсутствующих UI. Сверить GPL-2.0-or-later из README с декларацией пакета.",
    "ardour-lv2": "Точная ревизия форка, исходники встроенных LV2 и их зависимостей, локальные изменения и Waf. "
                  "Версия приложения служит ориентиром. Лицензии отдельных модулей требуют сверки.",
}
PRIVATE = re.compile(rb"(?i)(?:/(?:home|Users|root|tmp|private|run/user|var/(?:tmp|lib/pacman))/|"
                     rb"file://|[a-z]:\\users\\|(?:^|\n)%(?:PACKAGER|BUILDDATE|INSTALLDATE|REASON)%)")
HEX = r"[a-f0-9]{64}"


def require(test, message):
    if not test:
        raise ValueError(message)


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(chunk)
    return value.hexdigest()


def child(root, name):
    path = root
    for part in name.split("/"):
        require(part not in ("", ".", "..") and "\\" not in part, "Некорректный путь")
        path /= part
        require(not path.is_symlink(), f"Недопустимая ссылка {name}")
    return path


def unique(pairs):
    require(len(pairs) == len(dict(pairs)), "Повторный ключ описи")
    return dict(pairs)


def fields(path):
    # Read only one explicitly identified package. Never serialize desc, files or mtree.
    result = {}
    for block in path.read_text().split("\n\n"):
        lines = block.splitlines()
        if lines:
            result[lines[0]] = lines[1:]
    return result


def package_evidence(db, package, version, licenses, payload, changes):
    root = child(db, f"{package}-{version}")
    desc = child(root, "desc")
    status = {"metadata": "missing", "content_matches": 0, "original_matches": 0}
    if not desc.is_file():
        return status, []
    info = fields(desc)
    if (info.get("%NAME%") != [package] or info.get("%VERSION%") != [version]
            or info.get("%BASE%", [package]) != [BASE.get(package, package)]):
        status["metadata"] = "mismatch"
        return status, []
    status["metadata"] = "matched"
    declared = sorted(info.get("%LICENSE%", []))
    if any(v not in TEXTS[package] + ["zlib/libpng"] for v in declared):
        status["metadata"] = "unrecognized_license"
        return status, []
    status["licenses"] = declared
    status["license_match"] = sorted(licenses) == declared if licenses else None
    mtree = child(root, "mtree")
    status["mtree"] = "missing"
    if mtree.is_file():
        hashes = set()
        with gzip.open(mtree, "rt") as stream:
            for line in stream:
                hashes.update(re.findall(r"\bsha256digest=(" + HEX + r")\b", line))
        status["content_matches"] = sum(h in hashes for h in payload.values())
        status["original_matches"] = sum(c["before"] in hashes for c in changes.values())
        status["unmatched"] = sum(changes[p]["before"] not in hashes if p in changes else h not in hashes
                                  for p, h in payload.items())
        status["mtree"] = "content_only"
    files = child(root, "files")
    owned = fields(files).get("%FILES%", []) if files.is_file() else []
    docs = [name for name in ("LICENSE", "LICENSE.txt", "COPYING", "NOTICE", "COPYRIGHT")
            if f"usr/share/licenses/{package}/{name}" in owned]
    return status, docs


class Kit:
    def __init__(self, box, db, licenses, dest):
        self.box, self.db, self.licenses, self.dest = box, db, licenses, dest
        self.sums = {}
        for line in child(box, "SHA256SUMS").read_text().splitlines():
            require(re.fullmatch(HEX + "  .+", line) and line[66:] not in self.sums, "Ошибка SHA256SUMS")
            self.sums[line[66:]] = line[:64]
        self.records = {}

    def checked(self, name):
        path = child(self.box, name)
        require(path.is_file() and digest(path) == self.sums.get(name), f"Ошибка сверки {name}")
        return path

    def index(self, name):
        data = json.loads(self.checked(f"{DATA}/{name}").read_bytes(), object_pairs_hook=unique)
        require(isinstance(data, dict), "Некорректная опись")
        return data

    def inventory(self, prefix, index=None, source=None):
        root = child(self.box, prefix)
        names = set()
        for path in root.rglob("*"):
            require(not path.is_symlink() and (path.is_dir() or path.is_file()), "Специальный файл")
            if path.is_file():
                names.add(path.relative_to(root).as_posix())
        expected = {p[len(prefix)+1:] for p in self.sums if p.startswith(prefix + "/")}
        require(names and names == expected, f"Неполный комплект {prefix}")
        if index is not None:
            source = (source or prefix) + "/"
            require(names == {p[len(source):] for p in index["files"] if p.startswith(source)},
                    f"Различается состав {prefix}")
        result = {}
        for name in sorted(names):
            local = prefix + "/" + name
            path = self.checked(local)
            if index is not None:
                record = index["files"][source + name]
                require(record["sha256"] == self.sums[local] and record["size"] == path.stat().st_size,
                        f"Различаются описи для {local}")
            result[local] = self.sums[local]
        return result

    def document(self, entry, path, label, origin):
        if not path.is_file() or not path.stat().st_size:
            return False
        require(path.stat().st_size <= 4 * 1024 * 1024, "Слишком большой документ")
        data = path.read_bytes()
        data.decode("utf-8")
        require(data.strip() and b"\x00" not in data and not PRIVATE.search(data), f"Непереносимый документ {label}")
        relative = f"documents/{entry['package']}/{label}"
        target = self.dest / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as stream:
            stream.write(data)
        entry["documents"].append({"path": relative, "origin": origin, "sha256": digest(target)})
        return True

    def bundled(self, entry, name, label):
        if not child(self.box, name).is_file():
            return False
        return self.document(entry, self.checked(name), label, "bundle")

    def add(self, package, version, licenses, payload, *, key=None, edits=None, archive=None, locator=None):
        require(version is None or re.fullmatch(r"[0-9][A-Za-z0-9._+~:-]{0,80}", version), "Некорректная версия")
        require(isinstance(licenses, list) and all(v in TEXTS[package] + ["zlib/libpng"] for v in licenses),
                f"Изменились декларации {package}")
        changes = {}
        for path, old in sorted((edits or {}).items()):
            require(path in payload and re.fullmatch(HEX, old)
                    and re.fullmatch(r"[a-zA-Z0-9_./-]+", path), "Некорректная запись изменений")
            changes[path] = {"before": old, "after": payload[path]}
        entry = self.records[package] = {
            "package": package, "version": version, "bundle_licenses": licenses,
            "payload_files": len(payload), "changes": changes, "documents": [],
            "source_scope": SCOPE[package], "source_archive": None, "source_status": "absent",
            "missing_files": [], "unverified_files": [],
            "review": ["Проверить полноту исходников, уведомлений и материалов третьих сторон."],
        }
        if locator and LOCATORS.get(package) == locator:
            entry["project_locator_unverified"] = locator
        missing = entry["missing_files"]
        owned = []
        if package != "ardour-lv2" and version:
            evidence, owned = package_evidence(self.db, package, version, licenses, payload, changes)
            entry["pacman"] = evidence
            entry["source_package"] = BASE.get(package, package)
            if evidence["metadata"] != "matched":
                entry["review"].append("Нет подтверждения точной версии пакета.")
            if evidence.get("license_match") is False:
                entry["review"].append("Декларации лицензий расходятся.")
            if evidence.get("unmatched", len(payload)):
                entry["review"].append("Подтверждены не все контрольные суммы пакета.")
        elif version is None:
            entry["review"].append("Установить точную версию по поставляемому файлу.")

        for text in TEXTS[package]:
            filename = text + ".txt"
            location = f"notices/{key}" if key else "licenses"
            if not self.bundled(entry, f"{DATA}/{location}/{filename}", filename):
                if not self.document(entry, child(self.licenses, "spdx/" + filename), filename, "spdx"):
                    missing.append(filename)
                else:
                    entry["review"].append(f"В коробке нет {filename}. Вложена справочная копия SPDX.")
        for doc in DOCUMENTS.get(package, []):
            location = doc if doc == "COPYING" else f"{DATA}/{doc}"
            if not self.bundled(entry, location, doc.split("/")[-1]):
                missing.append(doc.split("/")[-1])
        direct = False
        for doc in owned:
            found = self.document(entry, child(self.licenses, package + "/" + doc), "package-" + doc, "package")
            direct |= found and doc in ("LICENSE", "LICENSE.txt", "COPYING")
        if key:
            for doc in ("LICENSE", "LICENSE.txt", "COPYING", "NOTICE", "COPYRIGHT"):
                found = self.bundled(entry, f"{DATA}/notices/{key}/{doc}", "bundle-" + doc)
                direct |= found and doc in ("LICENSE", "LICENSE.txt", "COPYING")
        if direct:
            entry["unverified_files"].append("upstream-LICENSE")
        else:
            missing.append("upstream-LICENSE")
        if archive:
            require(key and re.fullmatch(f"{DATA}/sources/{key}/[A-Za-z0-9_+.-]+", archive),
                    "Недопустимый путь исходников")
            if child(self.box, archive).is_file():
                file = self.checked(archive)
                require(file.stat().st_size > 0, "Пустой архив")
                entry["source_status"] = "unverified"
                entry["source_archive"] = {"sha256": digest(file), "verified": False,
                                           "size": file.stat().st_size}
                entry["review"].append("Файл заявлен как архив. Состав и соответствие сборке не подтверждены.")
            else:
                entry["source_status"] = "declared_but_missing"
                entry["review"].append("Заявленный файл исходников отсутствует.")
        # A declaration, a nonempty file or an upstream URL cannot establish correspondence.
        if entry["source_archive"]:
            entry["unverified_files"].append("corresponding-source.tar")
        else:
            missing.append("corresponding-source.tar")
        missing.extend(["BUILD.md", "patches-or-clean-tree.txt", "third-party-NOTICES"])
        if package != "ardour-lv2":
            missing.append("PKGBUILD")
        if changes:
            missing.append("bundle-changes.patch")
        return entry

    def runtime(self):
        present = [k for k in RUNTIME if child(self.box, "runtime/" + k).is_dir()]
        if not present:
            return
        data = self.index("runtime.json")
        require(data["schema"] == 1, "Неизвестная схема runtime")
        sources = self.index("sources/SOURCES.json") if child(self.box, f"{DATA}/sources/SOURCES.json").exists() else {}
        for key in present:
            meta = data["components"][key]
            package = meta["package"]
            require(package == RUNTIME[key] and meta["path"] == f"runtime/{key}", "Непредусмотренный пакет")
            source = sources.get(key)
            if source is not None:
                require((source["version"], source["package"]) == (meta["version"], package),
                        "Версия исходников не совпадает с описью")
            payload = self.inventory(meta["path"], data)
            ctl = "runtime/yabridge/yabridgectl"
            if ctl in payload:
                version = meta.get("utility", "").removeprefix("yabridgectl=")
                require(not version or meta["utility"].startswith("yabridgectl="), "Версия yabridgectl")
                self.add("yabridgectl", version or None, [], {ctl: payload.pop(ctl)}, locator=meta.get("upstream"))
            if payload:
                self.add(package, meta["version"], meta["licenses"], payload, key=key,
                         archive=source.get("archive") if source else None, locator=meta.get("upstream"))

    def plugins(self):
        root = child(self.box, LV2)
        if not root.is_dir():
            return
        builtins, data = {}, None
        for folder in sorted(root.glob("*.lv2")):
            name = folder.name
            prefix = f"{LV2}/{name}"
            if name in BUILTINS:
                builtins[name] = self.inventory(prefix)
                continue
            require(name in EXTERNAL, "Новый набор LV2 требует отдельной сверки")
            if data is None:
                data = self.index("lv2.json")
                require(data["schema"] == 1 and data["lv2_path"] == "lib/lv2", "Неизвестная схема LV2")
            meta = data["bundles"][name]
            require(meta["package"] == EXTERNAL[name], "Не совпадает пакет LV2")
            payload = self.inventory(prefix, data, "lib/lv2/" + name)
            edits = {prefix + "/" + p: v["original_sha256"] for p, v in meta.get("ttl_edits", {}).items()}
            for p, old in meta.get("resources", {}).get("gtk_rc_edits_original_sha256", {}).items():
                edits[prefix + "/" + p] = old
            entry = self.add(meta["package"], meta["version"], meta["licenses"], payload, edits=edits,
                             locator=meta.get("source_locator_unverified"))
            entry.update(bundle=name, plugins=len(meta["plugins"]))
        if builtins:
            candidates = [p for p in root.parent.glob("ardour-9.*") if re.fullmatch(r"ardour-9\.[0-9.]+", p.name)]
            version = None
            if len(candidates) == 1:
                version = self.checked("lib/ardour9/" + candidates[0].name).name.removeprefix("ardour-")
            entry = self.add("ardour-lv2", version, [], {k: v for files in builtins.values() for k, v in files.items()})
            entry.update(bundles=sorted(builtins), version_kind="application")

    def write(self):
        self.runtime()
        self.plugins()
        require(self.records, "Нет поддерживаемых компонентов")
        report = {"schema": 1, "publication_ready": False, "components": self.records}
        text = json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
        require(not PRIVATE.search(text.encode()), "Непереносимые данные")
        (self.dest / "source-kit.json").write_text(text, encoding="utf-8")
        lines = ["# Материалы поставки DAW Lab", "",
                 "Комплект неполный. Публикация заблокирована. Это техническая опись без правового заключения.",
                 "Для каждого компонента нужны исходники точной сборки, изменения, инструкции сборки и установки, "
                 "комплект зависимостей и уведомления. Имена недостающих материалов условны. "
                 "Текст SPDX не подтверждает наличие исходных уведомлений проекта. "
                 "Наличие файла не подтверждает соответствие сборке.",
                 "Контрольные суммы, сведения об изменениях и происхождении документов приведены в source-kit.json."]
        for package, record in sorted(self.records.items()):
            licenses = record["bundle_licenses"] or record.get("pacman", {}).get("licenses", [])
            lines.extend(["", f"## {package} · {record['version'] or 'версия не подтверждена'}", "",
                          "Декларация пакета — " + (", ".join(licenses) or "нет данных") + ".",
                          record["source_scope"], ""])
            if "project_locator_unverified" in record:
                lines.append("- Ориентир для поиска без проверки содержимого — " + record["project_locator_unverified"])
            lines.extend("- " + note for note in record["review"])
            lines.append("- Не найдены отдельными файлами — " + ", ".join(record["missing_files"]) + ".")
            if record["unverified_files"]:
                lines.append("- Требуют проверки — " + ", ".join(record["unverified_files"]) + ".")
            lines.extend("- " + doc["path"] for doc in record["documents"])
        (self.dest / "README.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
        sums = [f"{digest(p)}  {p.relative_to(self.dest)}\n" for p in sorted(self.dest.rglob("*")) if p.is_file()]
        (self.dest / "SHA256SUMS").write_text("".join(sums), encoding="utf-8")
        return report


def build(box, output, db, licenses):
    box, db, licenses = (p.resolve(strict=True) for p in (box, db, licenses))
    require(all(root.is_dir() for root in (box, db, licenses)), "Нужны каталоги входных данных")
    require(not output.is_symlink() and not any(output.resolve().is_relative_to(root) for root in (box, db, licenses))
            and (not output.exists() or (output.is_dir() and not any(output.iterdir()))),
            "Нужен отдельный пустой каталог")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staged = Path(tmp) / "kit"
        staged.mkdir()
        report = Kit(box, db, licenses, staged).write()
        staged.rename(output)
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pacman-db", type=Path, default=Path("/var/lib/pacman/local"))
    parser.add_argument("--licenses", type=Path, default=Path("/usr/share/licenses"))
    args = parser.parse_args()
    try:
        result = build(args.box, args.output, args.pacman_db, args.licenses)
        print("Компонентов", len(result["components"]), "· комплект неполный · см. README.md")
    except (ValueError, KeyError, TypeError, OSError, EOFError) as error:
        parser.error(str(error))
