#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage the pinned DAW Lab Calf upgrade, or reproduce its DSP from the included source."""
import argparse
import gzip
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve()
BASE = "72cad34cffaebfd6a844da164a6a2f941651842d092a7ffc0e3e0e5700ab8a46"
FIX = "cea46add0dae2785e4e20cef56708b0a560841fd9b8e95abbc97ac05a468de19"
DSP = "2f427deeb979aa70825e0ae75693eb444d41a6fff7862433fa157389aed6bec3"
CC = Path("/usr/share/licenses/spdx/CC-BY-SA-4.0.txt")
CC_SHA = "cde7883b9050a1104f4ac19a1572aafd6e5d7323b68351aaf51fbf4beba54966"
LV2 = "share/dawlab/lv2.json"
LICENSE = "share/dawlab/licenses/"
RECIPE = LICENSE + "calf/recipe/"
REPORT = "calf-resources.json"
CALF = "calf.lv2"
PREFIX = "lib/lv2/" + CALF + "/"
MODULE = PREFIX + "calf.so"
NOTICE = LICENSE + "NOTICE.txt"
VERSION = "0.90.9+dawlab.1"
GUIDE = f"""Calf {VERSION} · Linux x86_64
Сборка DSP из приложенных исходников, без установленного Calf и старого calf.so.
Потребуются Python 3.12+, GNU patch, CMake, Ninja, GCC/G++, pkg-config,
заголовки Expat, LV2 и FluidSynth. В каталоге recipe выполните

set -eu
d=$(mktemp -d)
tar -xzf source.tar.gz -C "$d"
python3 -IB "$d/source/upgrade_calf.py" rebuild-dsp --out "$d/result"
sha256sum "$d/result/calf.so"

Ожидаемый SHA-256 {DSP}
Проверено с GCC 16.2.1, CMake 4.5.0, FluidSynth 2.6.2 и LV2 1.18.10.
Другой компилятор или зависимости могут дать другие байты.
Скрипт собирает только DSP и сверяет его хеш. Установка не выполняется.
Готовые TTL и ресурсы взяты из calf 0.90.9-2. Для создания полного
комплекта с нуля нужны также базовый набор LV2 и инструмент упаковки.
"""


def require(ok, message):
    if not ok:
        raise ValueError(message)


def local(name):
    spec = importlib.util.spec_from_file_location(name, HERE.with_name(name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def file_info(path):
    st = path.lstat()
    require(stat.S_ISREG(st.st_mode) and st.st_nlink == 1, f"Not a standalone file: {path}")
    with path.open("rb") as stream:
        return dict(size=st.st_size, sha256=hashlib.file_digest(stream, "sha256").hexdigest())


def inventory(root):
    require(stat.S_ISDIR(root.lstat().st_mode), f"Invalid directory: {root}")
    return {str(p.relative_to(root)): file_info(p) for p in sorted(root.rglob("*"))
            if not stat.S_ISDIR(p.lstat().st_mode)}


def checked_manifest(root, name, digest):
    files = inventory(root)
    require(files.pop(name)["sha256"] == digest, f"Unexpected revision: {name}")
    return json.loads((root / name).read_bytes()), files


def inputs(base, fixed):
    report, original = checked_manifest(base, LV2, BASE)
    fix, payload = checked_manifest(fixed, REPORT, FIX)
    require(original == report["files"], "Base inventory mismatch")
    expected = {"source/" + k: v for k, v in fix["source"].items()}
    expected.update({fix["bundle"] + "/" + k: v for k, v in fix["files"].items()})
    require(payload == expected, "Candidate or source inventory mismatch")
    info = report["bundles"][CALF]
    require(info["plugins"] == fix["plugins"] and len(set(fix["plugins"])) == 52, "Unexpected Calf URIs")
    require(original[MODULE]["sha256"] == fix["original_sha256"] and
            fix["files"]["calf.so"]["sha256"] == DSP, "Unexpected DSP")
    before = {k.removeprefix(PREFIX): v for k, v in original.items() if k.startswith(PREFIX)}
    require(fix["files"] == before | {"calf.so": fix["files"]["calf.so"]}, "Changed Calf assets")
    return report, fix


def rebuild(out):
    # The pinned manifest covers both the imported builder and its patch.
    root = HERE.parent
    require(file_info(root / REPORT)["sha256"] == FIX, "Wrong recipe manifest")
    fix = json.loads((root / REPORT).read_bytes())
    for name, info in fix["source"].items():
        require(file_info(root / name) == info, f"Modified source: {name}")
    builder = local("calf_resources")
    with tempfile.TemporaryDirectory(prefix="calf-build-", dir="/tmp") as work:
        with tarfile.open(root / "calf-0.90.9.tar.gz", "r:gz") as archive:
            archive.extractall(work, filter="data")
        binary = builder.compile_dsp(Path(work), Path(work) / "calf-0.90.9")
        actual = file_info(binary)["sha256"]
        require(actual == DSP, f"Different DSP, check toolchain: {actual}")
        out.mkdir(mode=0o700)
        shutil.copyfile(binary, out / "calf.so")
        (out / "calf.so").chmod(0o755)
        print(f"calf.so  sha256={actual}")


def source_archive(dest, fixed, fix):
    sources = {"source/" + k: fixed / "source" / k for k in fix["source"]}
    sources.update({"source/" + REPORT: fixed / REPORT, "source/" + HERE.name: HERE})
    members = {"source/" + k: v for k, v in fix["source"].items()}
    members["source/" + REPORT] = file_info(fixed / REPORT)
    require(members["source/" + REPORT]["sha256"] == FIX, "Changed candidate report")
    members["source/" + HERE.name] = file_info(HERE)
    with dest.open("xb") as file, gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0) as zipped:
        with tarfile.open(mode="w", fileobj=zipped) as archive:
            for name, path in sorted(sources.items()):
                item = tarfile.TarInfo(name)
                item.size = members[name]["size"]
                with path.open("rb") as stream:
                    archive.addfile(item, stream)
    with tarfile.open(dest, "r:gz") as archive:
        require(archive.getnames() == sorted(members), "Archive inventory mismatch")
        for item in archive:
            with archive.extractfile(item) as stream:
                sha = hashlib.file_digest(stream, "sha256").hexdigest()
            require(item.isfile() and members[item.name] == dict(sha256=sha, size=item.size),
                    f"Corrupt archived source: {item.name}")
    return members


def notices(out, fixed, report, fix, origins):
    folder = out / RECIPE
    folder.mkdir()
    for name in ("AUTHORS", "COPYING", "COPYING.GPL", "COPYING.ASSETS", REPORT):
        src = name if name == REPORT else "source/" + name
        shutil.copyfile(fixed / src, folder / name)
        expected = FIX if name == REPORT else fix["source"][name]["sha256"]
        require(file_info(folder / name)["sha256"] == expected, f"Changed notice: {name}")
        origins[RECIPE + name] = "candidate/" + src
    shutil.copyfile(CC, folder / CC.name)
    require(file_info(folder / CC.name)["sha256"] == CC_SHA, "Unexpected SPDX CC BY-SA 4.0 text")
    origins[RECIPE + CC.name] = "spdx/" + CC.name
    members = source_archive(folder / "source.tar.gz", fixed, fix)
    (folder / "README.txt").write_text(GUIDE, encoding="utf-8")
    for path in (RECIPE + "source.tar.gz", RECIPE + "README.txt", NOTICE):
        origins[path] = "generated/" + HERE.name

    info = report["bundles"][CALF]
    original = {key: info[key] for key in ("version", "recipe", "mtree_verified", "materialized_links")}
    report["upgrade"] = dict(base_manifest_sha256=BASE, candidate_manifest_sha256=FIX,
                             original_calf=original, origins=origins)
    info.update(version=VERSION, mtree_verified=False, materialized_links={}, source_included=True,
                recipe=RECIPE + "README.txt", source=RECIPE + "source.tar.gz", source_members=members,
                asset_license="CC-BY-SA-4.0", asset_credit=fix["asset_credit"])
    info["license_documents"].extend("calf/recipe/" + name for name in
                                     ("COPYING", "COPYING.GPL", "COPYING.ASSETS", CC.name))
    info["notices"].extend(["calf/recipe/AUTHORS", "calf/recipe/README.txt"])
    info["resources"].update(compiled_data_root=None, compiled_soundfonts=[],
                             soundfont_prefix=fix["soundfont_prefix"])
    blockers = report["publication_blockers"]
    blockers.remove("calf: corresponding source and build recipe for this exact binary not included")
    blockers.append("calf: local DSP source supplied, upstream provenance and packaging completeness not verified")
    report["limitations"] = [s for s in report["limitations"] if not s.startswith("Calf DSP embeds ")]
    report["limitations"].append("Calf: system builds may require manual SoundFont selection for bundled banks.")
    text = (out / NOTICE).read_text(encoding="utf-8").split("Ссылки приведены")[0]
    text = text.replace("calf 0.90.9-2", f"calf {VERSION}").replace(
        "Рецепт сборки · " + original["recipe"],
        "Исходники и изменения DSP · calf/recipe/source.tar.gz\n"
        "Рецепт сборки и проверка · calf/recipe/README.txt\n"
        "Автор ресурсов · Calf Studio Gear · https://creativecommons.org/licenses/by-sa/4.0/\n"
        "Уведомления · calf/recipe/AUTHORS, COPYING, COPYING.GPL, COPYING.ASSETS, CC-BY-SA-4.0.txt\n"
        "Изменения DAW Lab · переносимые пути DSP, удалён системный путь к изображениям в gtk.rc.\n"
        "TTL и банки сохранены из calf 0.90.9-2. Для других наборов ссылки служат указателями.")
    (out / NOTICE).write_text(text + "\n".join(blockers) + "\n", encoding="utf-8")


def stage(base, fixed, out):
    report, fix = inputs(base, fixed)
    origins = {}
    for key, info in report["files"].items():
        dest = out / key
        dest.parent.mkdir(parents=True, exist_ok=True)
        src = base / key
        origins[key] = "base/" + key
        if key == MODULE:
            src = fixed / fix["bundle"] / "calf.so"
            info = fix["files"]["calf.so"]
            origins[key] = "candidate/" + str(src.relative_to(fixed))
        shutil.copyfile(src, dest)
        dest.chmod(0o755 if key.endswith(".so") else 0o644)
        require(file_info(dest) == info, f"Copy mismatch: {key}")
    notices(out, fixed, report, fix, origins)
    lv2 = local("bundle_lv2")
    packs = report["bundles"]
    calf = out / PREFIX
    require(lv2.metadata(calf) == (fix["plugins"], packs[CALF]["presets"]), "Calf TTL mismatch")
    packs[CALF]["binaries"] = lv2.elf_info(calf)
    require(lv2.discover(out / "lib/lv2", packs) == report["plugins"], "Lilv plugin count changed")
    report["files"] = inventory(out)
    require(report["files"].keys() == origins.keys(), "Incomplete file provenance")
    (out / LV2).write_text(json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return report


def upgrade(base, fixed, out):
    for path in (base, fixed):
        require(not path.is_symlink() and path.is_dir(), f"Not a physical input: {path}")
    base, fixed = base.resolve(strict=True), fixed.resolve(strict=True)
    out = out.parent.resolve(strict=True) / out.name
    require(not os.path.lexists(out) and not any(out.is_relative_to(p) for p in (base, fixed)),
            "Use a new output directory outside both inputs")
    require(not any(c in str(out) for c in ":;\n\r"), "Unsupported path separator")
    with tempfile.TemporaryDirectory(prefix=".calf-upgrade-", dir=out.parent) as tmp:
        target = Path(tmp) / "lv2"
        report = stage(base, fixed, target)
        local("assemble").publish(target, out)
    print(f"{report['plugins']} LV2 · Calf {VERSION} · {len(report['files'])} files · publication blocked")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    tasks = parser.add_subparsers(dest="action", required=True)
    package = tasks.add_parser("stage")
    package.add_argument("--base", type=Path, required=True)
    package.add_argument("--fixed", type=Path, required=True)
    for task in (package, tasks.add_parser("rebuild-dsp")):
        task.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if args.action == "stage":
        upgrade(args.base, args.fixed, args.out)
    else:
        require(not os.path.lexists(args.out) and not args.out.resolve().is_relative_to(HERE.parent),
                "Use a new directory outside the extracted source")
        rebuild(args.out)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, subprocess.SubprocessError, tarfile.TarError) as err:
        sys.exit(f"Calf upgrade failed: {err}")
