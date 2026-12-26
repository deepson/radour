#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Разделить локальную Linux-сборку Studio на проверяемые контексты flatpak-builder."""

import argparse
import configparser
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

from eq10q import ARCH, RUNTIME, plugin_files, regular, require, unique, verify
from prepare import APP, HERE, studio
from release_calf import RECIPE, calf_files, check_calf
from release_elf import Platform, digest, parent_dependencies

POINT = APP + ".LV2"
ABI = "lv2-1-26.08"
BRANCH = "26.08"
REF = f"app/{APP}/{ARCH}/{BRANCH}"
LV2 = "lib/ardour9/LV2"
INDEX = "share/dawlab/lv2.json"
LICENSES = "share/dawlab/licenses"
PROVIDERS = {"sapistaEQv2.lv2": ("EQ10Q", "eq10q"), "lsp-plugins.lv2": ("LSP", "lsp-plugins-lv2"),
             "calf.lv2": ("Calf", "calf")}
BUILTINS = {"a-comp.lv2", "a-delay.lv2", "a-eq.lv2", "a-exp.lv2", "a-fluidsynth.lv2",
            "a-reverb.lv2", "a-vapor.lv2", "reasonablesynth.lv2"}
DSP = "lsp-plugins-lv2.so"
UI = "lsp-plugins-lv2ui.so"


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, sort_keys=True, indent=2) + "\n", encoding="utf-8")


def recipe(provider, *, platform_fluid=False):
    require(provider in ("LSP", "EQ10Q", "Calf"), "Нет проверенного рецепта")
    guards = []
    # /usr in the builder belongs to the SDK, not necessarily to the target Platform.
    if provider == "Calf" and not platform_fluid:
        guards.append("test -f /app/lib/libfluidsynth.so.3")
    return {"id": POINT + "." + provider, "branch": ABI, "runtime": APP, "runtime-version": BRANCH,
            "sdk": "org.freedesktop.Sdk", "build-extension": True, "separate-locales": False,
            "build-options": {"prefix": "/app/extensions/LV2/" + provider, "no-debuginfo": True, "strip": False},
            "modules": [{"name": provider.lower(), "buildsystem": "simple",
                         "build-commands": [f'test "$FLATPAK_ARCH" = "{ARCH}"',
                                            f'test "$FLATPAK_DEST" = "/app/extensions/LV2/{provider}"',
                                            *guards,
                                            'cp -R payload/lv2 payload/share "$FLATPAK_DEST/"'],
                         "sources": [{"type": "dir", "path": "payload", "dest": "payload"}]}]}


def lsp_files(folder, meta):
    # Compare resolved local references against the same bundle after relocation.
    base = folder.as_uri() + "/"
    prefix = "http://lsp-plug.in/plugins/lv2/"
    ui = "http://lsp-plug.in/ui/lv2/"
    core = "http://lv2plug.in/ns/lv2core#"
    uiext = "http://lv2plug.in/ns/extensions/ui#"
    see = "http://www.w3.org/2000/01/rdf-schema#seeAlso"
    kind = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"

    def triples(name):
        text = subprocess.check_output(["serdi", "-i", "turtle", "-o", "ntriples", folder / name, base],
                                       text=True, env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"})
        links = set()
        for line in text.splitlines():
            if not any(token in line for token in ("<file:", "#binary>", "#seeAlso>", "#ui>", "#X11UI>", "#Plugin>")):
                continue
            match = re.fullmatch(r"<([^>]+)> <([^>]+)> <([^>]+)> \.", line)
            require(match, f"Неверная связь {name}")
            links.add(match.groups())
        return links

    require(set(meta["binaries"]) == {DSP, UI} and set(meta["plugins"]) == set(meta["interfaces"]),
            "Неполная пара DSP/UI")
    mapping, manifest = {}, set()
    for uri in meta["plugins"]:
        key = uri.removeprefix(prefix)
        require(uri.startswith(prefix) and re.fullmatch("[a-zA-Z0-9_]+", key) and uri not in mapping
                and meta["interfaces"][uri] == [UI], "Неверный URI LSP")
        ttl = key + ".ttl"
        window = ui + key
        shared = {(uri, core + "binary", base + DSP), (window, kind, uiext + "X11UI")}
        plugin = (uri, kind, core + "Plugin")
        manifest.update(shared | {plugin, (window, core + "binary", base + UI),
                                  (uri, see, base + ttl), (window, see, base + ttl)})
        # The detail file may declare a narrower LV2 class, e.g. UtilityPlugin.
        expected = shared | {(window, uiext + "binary", base + UI), (uri, uiext + "ui", window)}
        require(triples(ttl) - {plugin} == expected,
                f"Изменились ссылки DSP/UI в {ttl}")
        mapping[uri] = {"binary": DSP, "ttl": ttl, "ui": window, "ui_binary": UI}
    require(mapping and triples("manifest.ttl") == manifest, "Манифест LSP не совпадает с описью")
    require({f.name for f in folder.iterdir()} == {DSP, UI, "manifest.ttl"} | {v["ttl"] for v in mapping.values()},
            "Лишние файлы LSP")
    return mapping


def documents(provider, meta):
    licenses, notices = {
        "LSP": ({"GPL-3.0-or-later.txt", "LGPL-3.0-or-later.txt"}, {"lsp-plugins-lv2/licensing.html"}),
        "EQ10Q": ({"GPL-2.0-or-later.txt", "GPL-3.0-or-later.txt"}, {"eq10q/README"}),
        "Calf": ({"GPL-2.0-or-later.txt", "LGPL-2.0-or-later.txt"},
                 {"calf/AUTHORS", "calf/README.md", "calf/About.html"}),
    }[provider]
    extra = set()
    require(isinstance(meta["source_included"], bool), "Неизвестный формат исходников")
    if meta["source_included"]:
        require(provider == "Calf", "Неизвестный рецепт исходников")
        licenses.update("calf/recipe/" + n for n in ("COPYING", "COPYING.GPL", "COPYING.ASSETS", "CC-BY-SA-4.0.txt"))
        notices.update({"calf/recipe/AUTHORS", "calf/recipe/README.txt"})
        extra.update({RECIPE + "source.tar.gz", RECIPE + "calf-resources.json"})
    require(set(meta["license_documents"]) == licenses and set(meta["notices"]) == notices
            and len(meta["license_documents"]) == len(licenses) and len(meta["notices"]) == len(notices),
            f"Неполные или неизвестные документы {provider}")
    return {LICENSES + "/" + n for n in licenses | notices | {"NOTICE.txt"}} | extra


def stage_provider(box, root, name, data, sums, platform):
    provider, package = PROVIDERS[name]
    meta = data["bundles"][name]
    require(meta["architecture"] == ARCH and meta["package"] == package, f"Пакет {name}")
    source = f"lib/lv2/{name}/"
    installed = f"{LV2}/{name}/"
    regular(box, installed + "manifest.ttl")
    names = {path[len(source):] for path in data["files"] if path.startswith(source)}
    actual = set()
    for path in (box / installed).rglob("*"):
        require(not path.is_symlink() and (path.is_dir() or path.is_file()), f"Необычный файл {name}")
        if path.is_file():
            actual.add(path.relative_to(box / installed).as_posix())
    require(actual == names == {k[len(installed):] for k in sums if k.startswith(installed)},
            f"Состав {name} расходится с описью")
    docs = documents(provider, meta)
    legacy = provider == "Calf" and not meta["source_included"]
    if provider == "Calf":
        prefix = LICENSES + "/calf/"
        expected = {p for p in docs if p.startswith(prefix)}
        require({p for p in data["files"] if p.startswith(prefix)} == expected ==
                {p for p in sums if p.startswith(prefix)}, "Состав документов Calf")
    files = {}
    for rel in sorted(names):
        files[installed + rel] = (source + rel, f"lv2/{name}/{rel}")
    for rel in sorted(docs):
        files[rel] = (rel, rel)
    payload = root / provider / "payload"
    record = {"package": package, "version": meta["version"], "bundle": name, "plugins": len(meta["plugins"]),
              "shipped_path": installed, "blocked_by": []}
    hashes = {}
    for path, (original, target) in files.items():
        src = regular(box, path)
        expected = data["files"][original]
        require(expected["size"] == src.stat().st_size and digest(src) == expected["sha256"] == sums.get(path),
                f"Контрольная сумма {path}")
        hashes[target] = expected["sha256"]
        if not legacy:
            dest = payload / target
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dest)
            require(digest(dest) == hashes[target], f"Изменение при копировании {path}")
    require({n for n in names if n.endswith(".so")} == set(meta["binaries"]), "Неполная опись ELF")
    if legacy:
        require(meta["resources"]["compiled_data_root"] == "/usr/share/calf"
                and b"/usr/share/calf" in regular(box, installed + "calf.so").read_bytes(),
                "Неполный рецепт переносимого Calf")
        record["blocked_by"].append("Calf требует пересборки с переносимым путём к ресурсам /usr/share/calf")
        for spec in meta["binaries"].values():
            record["blocked_by"].extend(n for n in spec["needed"] if not platform.path(n).is_file())
        return record

    bundle = payload / "lv2" / name
    deferred = False
    provenance = {}
    if provider == "Calf":
        check_calf(payload, meta, data["files"], bundle)
        origins = data["upgrade"]["origins"]
        require(set(origins) == set(data["files"]) and all(
            re.fullmatch(r"(?:base|candidate|generated|spdx)/[a-zA-Z0-9_/.+-]+", value)
            and ".." not in value.split("/") for value in origins.values()), "Происхождение файлов Calf")
        provenance["upgrade"] = dict(data["upgrade"], origins={dst: origins[src] for src, dst in files.values()})
        record.update(resources="lv2/calf.lv2/resources", source=meta["source"], portable_resources=True)
        if not platform.path("libfluidsynth.so.3").is_file():
            record["blocked_by"].append("libfluidsynth.so.3")
            deferred = True
    mapping = {"LSP": lsp_files, "EQ10Q": plugin_files, "Calf": calf_files}[provider](bundle, meta)
    checked = {}
    for binary, spec in meta["binaries"].items():
        require(re.fullmatch(r"[a-zA-Z0-9_-]+\.so", binary), "Недопустимый путь ELF")
        checked[binary] = platform.audit(bundle / binary, spec, "lv2ui_descriptor" if binary == UI else "lv2_descriptor",
                                         defer_fluidsynth=deferred)
    deps = sorted({n for v in checked.values() for n in v["closure"]})
    for lib in deps + record["blocked_by"]:
        shadow = box / "lib/ardour9" / lib
        require(not shadow.exists() and not shadow.is_symlink(), f"Приложение перекрывает {lib}")
    manifest = recipe(provider, platform_fluid=provider == "Calf" and not deferred)
    dest = payload.parent / (manifest["id"] + ".json")
    save(dest, manifest)
    record.update(id=manifest["id"], branch=ABI, parent=REF, prefix=manifest["build-options"]["prefix"],
                  recipe_sha256=digest(dest), libraries=deps)
    report = payload / "share/dawlab/extension.json"
    save(report, {"schema": 1, **provenance, "extension": record, "origin": meta, "files": hashes, "plugins": mapping,
                  "elf": checked, "runtime": RUNTIME, "source_index_sha256": sums[INDEX],
                  "providers": {n: platform.providers[n] for n in deps},
                  "publication_ready": False, "source_publication_blockers": data["publication_blockers"],
                  "source_limitations": data["limitations"]})
    record["report_sha256"] = digest(report)
    return record


def check_parent_source(box, sums):
    link_index = "share/dawlab/SYMLINKS.txt"
    require(digest(regular(box, link_index)) == sums[link_index], "Опись ссылок изменилась")
    links = set((box / link_index).read_text().splitlines())
    for directory in ("lib/ardour9", "share/ardour9", "etc/ardour9", "share/locale"):
        if (box / directory).parent.is_symlink() or (box / directory).is_symlink():
            raise ValueError(f"Ссылка вместо {directory}")
        files = set()
        for path in (box / directory).rglob("*"):
            name = path.relative_to(box).as_posix()
            if path.is_symlink():
                require(f"{name} -> {path.readlink()}" in links and not path.readlink().is_absolute()
                        and path.resolve(strict=True).is_relative_to(box / directory)
                        and path.is_file(), f"Недопустимая ссылка {name}")
            if not path.is_dir():
                require(path.is_file() and digest(path) == sums.get(name), f"Изменён файл {name}")
                files.add(name)
        require(files == {n for n in sums if n.startswith(directory + "/")}, f"Неполный {directory}")


def split_parent(box, root, external):
    # Operate solely on the new context. The source and built-in bundles stay intact.
    dest = root / "Studio"
    dest.mkdir()
    studio(box, dest)
    tree = dest / "studio" / LV2
    for name in external:
        shutil.rmtree(tree / name)
    require(all(p.name in BUILTINS for p in tree.iterdir()), "Посторонние LV2 в приложении")
    launcher = dest / "dawlab-studio"
    text = launcher.read_text()
    marker = "export ARDOUR_SELF="
    require(text.count(marker) == 1, "Изменился формат оболочки")
    env = 'export DAWLAB_LOCALEDIR="$ARDOUR_DATA_PATH/locale"\n'
    if (dest / "studio/lib/ardour9/libsuil_x11_in_gtk2.so").is_file():
        env += 'export SUIL_MODULE_DIR="$ARDOUR_DLL_PATH"\n'
    launcher.write_text(text.replace(marker, env + marker))


def generate(box, platform, root, with_app=False):
    raw = regular(box, INDEX).read_bytes()
    data = json.loads(raw, object_pairs_hook=unique)
    sums = {}
    for line in regular(box, "SHA256SUMS").read_text().splitlines():
        require(re.fullmatch(r"[a-f0-9]{64}  .+", line) and line[66:] not in sums, "Ошибка SHA256SUMS")
        sums[line[66:]] = line[:64]
    require(hashlib.sha256(raw).hexdigest() == sums[INDEX] and data["schema"] == 1 and data["lv2_path"] == "lib/lv2",
            "Не совпадает опись LV2")
    external = set(data["bundles"])
    require(external and external <= PROVIDERS.keys(), "Неизвестный набор LV2")
    require(not (box / "lib").is_symlink() and not (box / "lib/ardour9").is_symlink()
            and not (box / LV2).is_symlink(), "Неверный каталог LV2")
    present = {p.name for p in (box / LV2).iterdir()}
    require(present - BUILTINS == external, "Не совпадают комплекты в приложении и описи")
    app = parent_dependencies(box / "lib/ardour9", platform)
    for name, value in app["checked"].items():
        require(sums["lib/ardour9/" + name] == value, f"Изменился {name}")
    app.update(ref=REF, builtins=sorted(present & BUILTINS), staged=with_app)
    providers = {}
    uris = set()
    for name in sorted(external):
        ids = data["bundles"][name]["plugins"]
        require(not uris.intersection(ids) and len(ids) == len(set(ids)), "Повторный URI")
        uris.update(ids)
        providers[PROVIDERS[name][0]] = stage_provider(box, root, name, data, sums, platform)
    require(len(uris) == data["plugins"], "Число URI не совпадает")
    if with_app:
        check_parent_source(box, sums)
        split_parent(box, root, external)
        app["launcher_sha256"] = digest(root / "Studio/dawlab-studio")
        app["recipe_sha256"] = digest(root / "Studio" / (APP + ".json"))
    report = {"schema": 1, "application": app, "extensions": providers, "runtime": RUNTIME,
              "index_sha256": sums[INDEX], "publication_ready": False, "flatpak_build_verified": False}
    save(root / "release.json", report)
    return report


def metadata(root):
    require(not root.is_symlink(), "Ссылка вместо результата сборки")
    data = configparser.ConfigParser(interpolation=None)
    data.optionxform = str
    with regular(root, "metadata").open() as stream:
        data.read_file(stream)
    require(not data.defaults() and not any(s.endswith("Bus Policy") for s in data), "Лишние права D-Bus")
    return data


def check_builds(root, builds, report):
    for name, info in report["extensions"].items():
        target = builds / name
        if info["blocked_by"]:
            require(not target.exists() and not target.is_symlink(), f"Заблокирован {name}")
            continue
        data = metadata(target)
        require(set(data.sections()) <= {"Runtime", "ExtensionOf", "Build"}
                and data["Runtime"]["name"] == info["id"] and "command" not in data["Runtime"]
                and data["Runtime"].get("runtime", RUNTIME) in (RUNTIME, REF.removeprefix("app/"))
                and data["Runtime"].get("sdk", f"org.freedesktop.Sdk/{ARCH}/{BRANCH}")
                == f"org.freedesktop.Sdk/{ARCH}/{BRANCH}"
                and data["ExtensionOf"]["ref"] == REF, f"Метаданные расширения {name}")
        verify(root / name / "payload", target / "files")
    if report["application"]["staged"]:
        target = builds / "Studio"
        data = metadata(target)
        files = target / "files"
        require(not files.is_symlink() and data["Application"]["name"] == APP
                and data["Application"]["runtime"] == RUNTIME
                and data["Application"]["command"] == "dawlab-studio"
                and set(data["Context"]) == {"sockets"}
                and set(data["Context"]["sockets"].strip(";").split(";")) == {"x11", "pulseaudio"}
                and "Environment" not in data, "Права или команда приложения")
        require(dict(data["Extension " + POINT]) == {
            "directory": "extensions/LV2", "version": ABI, "subdirectories": "true",
            "no-autodownload": "true", "autodelete": "true"}, "Изменена точка расширения")
        for section in data:
            if section.startswith("Extension ") and section != "Extension " + POINT:
                require(section == "Extension " + APP + ".Debug" and data[section]["directory"] == "lib/debug",
                        "Лишняя точка расширения")
        mount = files / "extensions/LV2"
        require(not mount.parent.is_symlink() and not mount.is_symlink() and not any(mount.iterdir()),
                "Точка расширения занята")
        require(digest(regular(files, "bin/dawlab-studio")) == report["application"]["launcher_sha256"],
                "Изменена оболочка")
        regular(files, "lib/ardour9/dawlab-main")
        require(not (files / LV2).is_symlink() and (files / LV2).is_dir(), "Неверный каталог встроенных LV2")
        for info in report["extensions"].values():
            for lib in info.get("libraries", []):
                for folder in ("lib", "lib/ardour9"):
                    path = files / folder / lib
                    require(not path.exists() and not path.is_symlink(), f"Перекрыта библиотека {lib}")
        require(all(p.is_dir() and not p.is_symlink() for p in (files / LV2).iterdir())
                and sorted(p.name for p in (files / LV2).iterdir()) == report["application"]["builtins"],
                "Повторная поставка внешних LV2")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path)
    parser.add_argument("platform", type=Path)
    parser.add_argument("--with-app", action="store_true", help="Подготовить также контекст приложения")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path, help="Новый каталог результатов")
    mode.add_argument("--verify-builds", type=Path, help="Каталог с результатами сборки расширений")
    args = parser.parse_args()
    try:
        box = args.box.resolve(strict=True)
        runtime = args.platform.resolve(strict=True)
        out = args.output
        if out:
            require(not out.exists() and not out.is_symlink()
                    and not any(out.resolve().is_relative_to(root) for root in (box, runtime)), "Нужен новый каталог")
        with tempfile.TemporaryDirectory(dir=out.parent if out else None) as tmp:
            root = Path(tmp).resolve() / "stage"
            root.mkdir()
            report = generate(box, Platform(runtime), root, args.with_app)
            if out:
                root.rename(out)
            else:
                check_builds(root, args.verify_builds, report)
            for name, item in report["extensions"].items():
                print(name, item["plugins"], item["blocked_by"] or item["prefix"])
            print("Прямые зависимости редактора вне платформы:", len(report["application"]["missing_direct"]))
            print("Публикация заблокирована")
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.CalledProcessError,
            configparser.Error, tarfile.TarError, EOFError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
