#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Подготовить одно локальное расширение LV2 для Studio на Freedesktop 26.08."""

import argparse
import configparser
import hashlib
import io
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

from eq10q import ARCH, RUNTIME, regular, require, unique, verify
from release import (APP, BRANCH, BUILTINS, INDEX, LV2, PROVIDERS, REF, check_parent_source,
                     metadata, save, split_parent)
from release_calf import check_calf
from release_elf import digest
from studio_deps import Audit, PLAN, source_plan

# Measured share/dawlab/lv2.json of the reviewed lv2-45 snapshot.
PIN = "752158671b54f0c5a1c47bd379e8a0f1db4fb3f3160d4670a0e0f56359d9f02a"
ID = APP + ".LinuxAudio.Native"
DIRECTORY = "extensions/LinuxAudio/Native"
PREFIX = "/app/" + DIRECTORY
POINT = {"directory": DIRECTORY, "version": BRANCH, "no-autodownload": True, "autodelete": True}
COUNTS = {"lsp-plugins.lv2": 198, "sapistaEQv2.lv2": 17, "calf.lv2": 52}
ARCHIVE = "native-lv2.tar"
GUARDS = [f'test "$FLATPAK_ARCH" = "{ARCH}"', f'test "$FLATPAK_DEST" = "{PREFIX}"',
          "test -f /app/lib/libfluidsynth.so.3"]
COPY = 'cp -R lib share "$FLATPAK_DEST/"'


def checked_input(source):
    index = regular(source, INDEX)
    require(digest(index) == PIN, "Нужна проверенная опись lv2-45")
    data = json.loads(index.read_bytes(), object_pairs_hook=unique)
    require(data["schema"] == 1 and data["lv2_path"] == "lib/lv2"
            and data["publication_ready"] is False and set(data["bundles"]) == set(COUNTS),
            "Неверная схема или состав LV2")
    uris, binaries = set(), {}
    for bundle, meta in data["bundles"].items():
        ids = set(meta["plugins"])
        require(meta["architecture"] == ARCH and len(ids) == len(meta["plugins"]) == COUNTS[bundle]
                and not uris.intersection(ids), f"Архитектура или URI {bundle}")
        uris.update(ids)
        for binary in meta["binaries"]:
            binaries[f"lib/lv2/{bundle}/{binary}"] = "lv2_ui" if binary.endswith("ui.so") else "lv2_dsp"
    require(len(uris) == data["plugins"] == 267, "Количество URI")
    files = dict(data["files"])
    require(set(data["upgrade"]["origins"]) == set(files)
            and {n for n in files if n.endswith(".so")} == set(binaries), "Опись происхождения или ELF")
    files[INDEX] = {"size": index.stat().st_size, "sha256": PIN}
    actual = set()
    for path in source.rglob("*"):
        require(not path.is_symlink() and (path.is_dir() or path.is_file()), "Ссылка или специальный файл")
        if path.is_file():
            actual.add(path.relative_to(source).as_posix())
    require(actual == set(files), "Лишние или отсутствующие файлы lv2-45")
    for name, info in files.items():
        require(name.startswith(("lib/lv2/", "share/dawlab/")) and re.fullmatch(r"[a-zA-Z0-9_/.+-]+", name),
                "Недопустимый путь в описи")
        path = regular(source, name)
        require(path.stat().st_size == info["size"] and digest(path) == info["sha256"],
                f"Неверный размер или хеш {name}")
    check_calf(source, data["bundles"]["calf.lv2"], files)
    return data, files, binaries


def pack(source, files, archive):
    # USTAR with fixed ownership, modes and timestamps. No paths from the build machine.
    with tarfile.open(archive, "x", format=tarfile.USTAR_FORMAT) as stream:
        for name in sorted(files):
            header = tarfile.TarInfo(name)
            header.size = files[name]["size"]
            header.mode = 0o755 if name.endswith(".so") else 0o644
            with regular(source, name).open("rb") as content:
                payload = content.read(header.size + 1)
            require(len(payload) == header.size and hashlib.sha256(payload).hexdigest() == files[name]["sha256"],
                    f"Изменение при упаковке {name}")
            stream.addfile(header, io.BytesIO(payload))
    return digest(archive)


def manifest(checksum):
    return {"id": ID, "branch": BRANCH, "runtime": APP, "runtime-version": BRANCH,
            "sdk": "org.freedesktop.Sdk", "build-extension": True, "separate-locales": False,
            "build-options": {"prefix": PREFIX, "strip": False, "no-debuginfo": True},
            "modules": [{"name": "native-lv2", "buildsystem": "simple",
                         "build-commands": [*GUARDS, COPY],
                         "sources": [{"type": "archive", "path": ARCHIVE, "sha256": checksum,
                                      "strip-components": 0}]}]}


def parent_context(box, output):
    # Replace the earlier per-vendor point. Never include a second copy of the same URIs.
    sums = {}
    for line in regular(box, "SHA256SUMS").read_text().splitlines():
        require(re.fullmatch(r"[a-f0-9]{64}  .+", line) and line[66:] not in sums, "Опись Studio")
        sums[line[66:]] = line[:64]
    check_parent_source(box, sums)
    external = {p.name for p in (box / LV2).iterdir()} - BUILTINS
    require(external <= PROVIDERS.keys(), "Неизвестный комплект Studio")
    split_parent(box, output, external)
    context = output / "Studio"
    recipe = context / (APP + ".json")
    parent = json.loads(recipe.read_bytes(), object_pairs_hook=unique)
    require(parent["runtime"] == "org.freedesktop.Platform" and parent["runtime-version"] == parent["branch"] == BRANCH
            and parent["finish-args"] == ["--no-inherit-permissions", "--socket=x11", "--socket=pulseaudio"],
            "Неверные версия или права приложения")
    parent["add-extensions"] = {ID: POINT}
    commands = parent["modules"][0]["build-commands"]
    require(commands[-1] == 'install -d "$FLATPAK_DEST/extensions/LV2"', "Изменился рецепт Studio")
    commands[-1] = f'install -d "$FLATPAK_DEST/{DIRECTORY}"'
    save(recipe, parent)
    launcher = context / "dawlab-studio"
    text = launcher.read_text()
    start, end = text.index("# Lilv scans"), text.index('exec "$ARDOUR_DLL_PATH/dawlab-main"')
    search = ('LV2_PATH=/app/lib/lv2:/usr/lib/lv2\n'
              f'if [ -d "{PREFIX}/lib/lv2" ]; then\n'
              f'    LV2_PATH="$LV2_PATH:{PREFIX}/lib/lv2"\n'
              'fi\nexport LV2_PATH\n')
    launcher.write_text(text[:start] + search + text[end:])
    return {"recipe_sha256": digest(recipe), "launcher_sha256": digest(launcher),
            "box_sha256": digest(box / "SHA256SUMS"), "launch_verified": False}


def audit(source, runtime, files, binaries, stage):
    # Use a private tree with only the exact 20 libraries. Never fall back to host libraries.
    with tempfile.TemporaryDirectory() as tmp:
        box = Path(tmp).resolve()
        sums = []
        for name in sorted(binaries):
            target = box / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(regular(source, name), target)
            sums.append(f"{files[name]['sha256']}  {name}\n")
        (box / "SHA256SUMS").write_text("".join(sums))
        checker = Audit(box, runtime, stage)
        result = checker.graph("native", binaries, source_plan(json.loads(PLAN.read_bytes())))
        result["objects"] = {name: data[0] for name, data in checker.cache.items()}
        return result


def generate(source, runtime, output, studio=None, stage=None):
    data, files, binaries = checked_input(source)
    result = audit(source, runtime, files, binaries, stage)
    # The parent searches its own private libdir first, before /app/lib and /usr.
    for obj in result["objects"].values():
        for soname in obj["needed"]:
            for tree in (studio, stage):
                if tree:
                    shadow = tree / "lib/ardour9" / soname
                    require(not shadow.exists() and not shadow.is_symlink(),
                            f"Библиотека Studio перекрывает провайдера {soname}")
    native = output / "Native"
    native.mkdir()
    checksum = pack(source, files, native / ARCHIVE)
    recipe = native / (ID + ".json")
    save(recipe, manifest(checksum))
    fluid = bool(stage and (stage / "lib/libfluidsynth.so.3").is_file())
    report = {"schema": 1, "id": ID, "stage_has_fluidsynth": fluid,
              "ref": f"runtime/{ID}/{ARCH}/{BRANCH}", "extension_of": REF,
              "base": RUNTIME, "point": POINT, "lv2_path": PREFIX + "/lib/lv2",
              "source_index_sha256": PIN, "archive_sha256": checksum, "recipe_sha256": digest(recipe),
              "files": len(files), "plugins": data["plugins"], "bundles": COUNTS,
              "publication_ready": False, "publication_blockers": data["publication_blockers"],
              "flatpak_build_verified": False, "abi": result}
    if studio:
        report["studio"] = parent_context(studio, output)
    save(output / "native.json", report)
    return report


def check_build(source, build):
    data = metadata(build)
    require(set(data.sections()) <= {"Runtime", "ExtensionOf", "Build"} and data["Runtime"]["name"] == ID
            and data["Runtime"].get("runtime", RUNTIME) in (RUNTIME, REF.removeprefix("app/"))
            and data["Runtime"].get("sdk", f"org.freedesktop.Sdk/{ARCH}/{BRANCH}") == f"org.freedesktop.Sdk/{ARCH}/{BRANCH}"
            and "command" not in data["Runtime"] and data["ExtensionOf"]["ref"] == REF
            and "directory" not in data["ExtensionOf"],
            "Привязка или права расширения")
    verify(source, build / "files")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("platform", type=Path)
    parser.add_argument("--studio", type=Path, help="Дополнительно подготовить каталог родителя из коробки")
    parser.add_argument("--stage", type=Path, help="Префикс с lib/ из сборки для целевого SDK")
    parser.add_argument("--require-abi", action="store_true")
    parser.add_argument("--verify-build", type=Path, help="Сверить результат сборки расширения")
    parser.add_argument("--output", type=Path, required=True, help="Новый каталог")
    args = parser.parse_args()
    try:
        source, runtime, studio, stage = [p.resolve(strict=True) if p else None
                                         for p in (args.source, args.platform, args.studio, args.stage)]
        out = args.output
        require(not out.exists() and not out.is_symlink()
                and not any(out.resolve().is_relative_to(root.resolve()) for root in (source, runtime, studio, stage, args.verify_build) if root),
                "Нужен новый выходной каталог вне входных деревьев")
        with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
            context = Path(tmp).resolve() / "kit"
            context.mkdir()
            report = generate(source, runtime, context, studio, stage)
            if args.verify_build:
                check_build(source, args.verify_build)
                report["build_files_and_metadata_match"] = True
                save(context / "native.json", report)
            context.rename(out)
        result = report["abi"]
        print(report["ref"], report["plugins"], "LV2", report["archive_sha256"])
        print("Недостающие SONAME", sorted(result["missing"]), "ABI", result["closed"])
        print("Публикация заблокирована")
        if args.require_abi and not (result["closed"] and report["stage_has_fluidsynth"]):
            raise SystemExit(1)
    except (OSError, KeyError, ValueError, TypeError, RuntimeError, tarfile.TarError, EOFError,
            subprocess.CalledProcessError, configparser.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
