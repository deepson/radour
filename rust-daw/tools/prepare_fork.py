#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Развернуть Ardour 9.8 и исходники DAW Lab офлайн в НОВОМ каталоге."""
import argparse
import hashlib
import io
import os
from pathlib import Path, PurePosixPath
import shutil
import stat
import subprocess
import sys
import tarfile

PROJECT = Path(__file__).resolve().parents[1]
UPSTREAM = PROJECT / "upstream"
REMOTE = "https://github.com/Ardour/ardour.git"
COMMIT = "22ed8656c2533e325322ff11831448e5123e0d4b"
TREE = "55937e8b434678f3185c02ba534bc8143891dd6f"
TAG = "059c95883d8158b03f632056ba36e5c7de91ef28"
SHA256 = {
    "tar.gz": "76c40e0e641602926ee3242466176c1d88e13959649de8d9f434878bba523d7b",
    "commit": "34cd93f5bf187d4b74b3bc0968b9e454367753069ce96add0c379e83ffefbe09",
    "tag": "763c64a50e68e00abeca78b34baed1add77f87e613039d916ef60044d12a7000",
}
# Same values and layout as create_stored_revision() in Ardour's wscript.
REVISION = ('#include "ardour/revision.h"\n'
            'namespace ARDOUR { const char* revision = "9.8"; '
            'const char* date = "2026-08-19"; }\n')


def verified(kind):
    path = UPSTREAM / ("ardour-9.8." + kind)
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != SHA256[kind]:
        raise ValueError(f"SHA-256 не совпадает. Распаковка отменена. Файл {path}")
    return raw


def unpack(raw, dest):
    """The pinned tar contains only regular files in a single top-level folder."""
    count = 0
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r|gz") as archive:
        for item in archive:
            parts = PurePosixPath(item.name).parts
            if (not item.isfile() or len(parts) < 2 or parts[0] != "ardour-9.8"
                    or parts[1] == "rust-daw" or "\\" in item.name
                    or any(p in {"..", ".git"} for p in parts)
                    or item.mode not in {0o644, 0o755}):
                raise ValueError(f"Недопустимый элемент архива {item.name}")
            path = dest.joinpath(*parts[1:])
            path.parent.mkdir(parents=True, exist_ok=True)
            with archive.extractfile(item) as src, path.open("xb") as out:
                shutil.copyfileobj(src, out)
            path.chmod(item.mode)
            count += 1
    if count != 6453:
        raise ValueError(f"В дереве {count} файлов вместо 6453")


def git(dest, *args, data=b""):
    # Never use the caller's repository, index, hooks, user filters or templates.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    result = subprocess.run(["git", "-c", "core.autocrlf=false", *args],
                            cwd=dest, env=env, input=data, stdout=subprocess.PIPE,
                            check=True)
    return result.stdout.decode("utf-8").strip()


def restore_git(dest, objects):
    """Rebuild the real one-commit shallow base without inventing a root commit."""
    git(dest, "init", "--quiet", "--template=", "--initial-branch=daw-lab",
        "--object-format=sha1")
    git(dest, "add", "--force", "--", ".")
    if git(dest, "write-tree") != TREE:
        raise ValueError("Хеш дерева не соответствует оригиналу Ardour 9.8")
    for kind, expected in [("commit", COMMIT), ("tag", TAG)]:
        obj = git(dest, "hash-object", "-t", kind, "-w", "--stdin", data=objects[kind])
        if obj != expected:
            raise ValueError(f"Неверный Git-объект {kind}")
    (dest / ".git/shallow").write_text(COMMIT + "\n", encoding="ascii")
    git(dest, "update-ref", "refs/heads/daw-lab", COMMIT)
    git(dest, "update-ref", "refs/tags/9.8", TAG)
    git(dest, "remote", "add", "upstream", REMOTE)
    if git(dest, "describe", "HEAD") != "9.8":
        raise ValueError("Не удалось восстановить исходный тег 9.8")


def project_sources():
    """Select text sources and notices, never executables, recordings or archives."""
    roots = {"crates", "tools", "docs", "examples", "upstream", "licenses", "LICENSES"}
    skip = {".git", "bin", "target", "build", "__pycache__", ".venv", "node_modules"}
    suffixes = {".rs", ".toml", ".sh", ".py", ".md", ".lua", ".srt", ".h", ".cc",
                ".c", ".hpp", ".cpp", ".txt", ".json", ".csv", ".xml", ".wgsl"}
    fixed = {".gitignore", "Cargo.lock", "README", "PACKAGER_README", "TRANSLATORS"}
    for base, directories, files in os.walk(PROJECT, followlinks=False):
        root = Path(base)
        if "wscript" in files and (root / "libs/pbd/pbd/control_math.h").is_file():
            # Another extraction may already exist under a source directory.
            directories.clear()
            continue
        directories[:] = sorted(d for d in directories if d not in skip
                                and (root != PROJECT or d in roots)
                                and not (root / d).is_symlink())
        for name in sorted(files):
            path = root / name
            is_notice = name.startswith(("COPYING", "LICENSE", "NOTICE", "AUTHORS"))
            if path.suffix not in suffixes and name not in fixed and not is_notice:
                continue
            if root == PROJECT and path.suffix in {".json", ".csv", ".xml", ".srt"}:
                continue
            if not stat.S_ISREG(path.lstat().st_mode):
                raise ValueError(f"Ожидался обычный файл исходников {path}")
            data = path.read_bytes()
            if b"\0" in data:
                raise ValueError(f"Двоичные данные вместо текста в файле {path}")
            yield path.relative_to(PROJECT), data


def prepare(dest, use_git):
    if os.path.lexists(dest):
        raise ValueError(f"Требуется новый каталог. Уже существует {dest}")
    if not dest.parent.is_dir():
        raise ValueError(f"Родительский каталог отсутствует {dest.parent}")
    if use_git and not shutil.which("git"):
        raise ValueError("Для --git нужен Git с поддержкой --initial-branch")
    archive = verified("tar.gz")
    objects = {kind: verified(kind) for kind in ("commit", "tag")} if use_git else {}
    files = dict(project_sources())
    required = ("Cargo.toml", "Cargo.lock", "COPYING", "crates/core/src/ardour.rs")
    for name in required:
        if Path(name) not in files:
            raise ValueError(f"Отсутствует исходный файл {name}")
    dest.mkdir(mode=0o700, exist_ok=False)
    unpack(archive, dest)
    if use_git:
        restore_git(dest, objects)
    else:
        (dest / "libs/ardour/revision.cc").write_text(REVISION, encoding="ascii")
    overlay = dest / "rust-daw"
    overlay.mkdir()
    manifest = []
    for rel, data in sorted(files.items()):
        out = overlay / rel
        out.parent.mkdir(parents=True, exist_ok=True)
        with out.open("xb") as f:
            f.write(data)
        out.chmod(0o755 if rel.suffix == ".sh" or data.startswith(b"#!/") else 0o644)
        manifest.append(f"{hashlib.sha256(data).hexdigest()}  {rel.as_posix()}\n")
    (overlay / "SOURCE-MANIFEST.sha256").write_text("".join(manifest), encoding="utf-8")
    if use_git:
        git(dest, "add", "--force", "--", "rust-daw")
        print("Git HEAD 9.8. Изменения rust-daw/ добавлены в индекс без коммита.")
    print(f"Готово. Ardour 9.8, 6453 файла. DAW Lab, {len(files)} файлов. Путь {dest}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="Новый каталог назначения")
    parser.add_argument("--git", action="store_true", help="Восстановить тег и коммит Git")
    args = parser.parse_args()
    try:
        prepare(args.destination.expanduser().absolute(), args.git)
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(f"Ошибка. {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
