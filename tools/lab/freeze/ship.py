#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a relocatable, synthetic-only D5 Linux preview from a trusted Waf build."""
import argparse
import ctypes
import hashlib
import inspect
import io
import json
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import sys
import tempfile
import zipfile

sys.dont_write_bytecode = True
import builder
import effect_cache
import freeze
import freeze_archive
import safety
import session_cache
from safety import directory, read_file, require, write_new


COMMAND = "d5-freeze"
ARCHIVE = "d5-runtime.zip"
INDEX = "manifest.json"
ROOT = Path(__file__).resolve().parents[3]
LIMIT = 192 << 20

# This prologue is emitted into the installed command. The only Python
# dependencies at run time are the interpreter and its standard library.
PROLOGUE = '''#!/usr/bin/python3 -ISB
# SPDX-License-Identifier: GPL-3.0-or-later
"""D5 Linux preview. Synthetic sessions only. Also available: session-cache, effect-cache and archive."""
import argparse
import ctypes
import io
import json
import math
import re
import secrets
import shutil
import subprocess
import sys
import zipfile
import zlib
'''

RUNTIME = '''
def unpack(job):
    # The executable is the local trust anchor. No package code is imported.
    launcher = Path(__file__).absolute()
    package = launcher.parent
    meta = launcher.lstat()
    require(stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1, "Invalid command path")
    with directory(package) as parent:
        require(set(os.listdir(parent)) == set(INSTALLED), "Unexpected or missing preview file")
    index = read_file(package / INDEX, 1 << 20)
    require(hashlib.sha256(index).hexdigest() == INDEX_HASH, "Manifest mismatch")
    manifest = json.loads(index)
    for name, digest in manifest["notices"].items():
        require(hashlib.sha256(read_file(package / name)).hexdigest() == digest, "Changed notice")
    blob = read_file(package / ARCHIVE, manifest["bytes"])
    require(len(blob) == manifest["bytes"] and hashlib.sha256(blob).hexdigest() == manifest["sha256"],
            "Preview archive mismatch")
    with zipfile.ZipFile(io.BytesIO(blob)) as archive:
        members = manifest["members"]
        require(archive.namelist() == sorted(members), "Unexpected archive entries")
        for entry in archive.infolist():
            name = entry.filename
            rel = Path(name)
            item = members[name]
            require(not rel.is_absolute() and ".." not in rel.parts and name == rel.as_posix() and
                    stat.S_ISREG(entry.external_attr >> 16) and entry.file_size == item["bytes"],
                    "Invalid preview member")
            data = archive.read(entry)
            require(hashlib.sha256(data).hexdigest() == item["sha256"], "Preview member mismatch")
            path = job.tmp / rel
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            write_new(path, data)
            require(read_file(path, item["bytes"]) == data, "Incomplete runtime copy")
    job.binary.chmod(0o700)
    return manifest["core"]


class Job:
    def __init__(self, tmp, *, gain_fixture=False):
        self.tmp = tmp
        self.binary = tmp / "worker"
        self.original = tmp / "seed" / "Fixture"
        self.private = tmp / "bundled"
        self.empty = self.private / "empty"
        self.empty.mkdir(parents=True)
        self.core = unpack(self)
        self.env = dict(PATH=self.empty, LC_ALL="C", HOME=tmp, TMPDIR=tmp, LD_LIBRARY_PATH=tmp / "runtime",
                        ARDOUR_NO_PATCHFILES="1", ARDOUR_CONFIG_PATH=self.empty, ARDOUR_DATA_PATH=self.empty,
                        ARDOUR_DLL_PATH=self.private, ARDOUR_BACKEND_PATH=self.private / "backends/dummy",
                        ARDOUR_PANNER_PATH=self.empty, ARDOUR_SURFACES_PATH=self.empty,
                        LADSPA_PATH=self.empty, LV2_PATH=self.empty, VST_PATH=self.empty, VST3_PATH=self.empty)
        write_new(tmp / "outside", b"unreadable after isolation")
        self.original.parent.mkdir()
        report, data = self.worker(self.original.parent, "seed-gain" if gain_fixture else "seed", 1, 0, -1)
        require(not data and int(report["end"]) == END, "Incomplete dry fixture")
        self.files = snapshot(self.original)
        preflight(self.files)
        self.digest = seal(self.files)
'''


ENTRY = '''
if __name__ == "__main__":
    if sys.argv[1:2] == ["archive"]:
        parser, _ = archive_parser("d5-freeze archive")
        sys.exit(archive_cli(parser.parse_args(sys.argv[2:]), Job))
    if sys.argv[1:2] == ["effect-cache"]:
        parser, _ = fx_parser("d5-freeze effect-cache")
        sys.exit(fx_cli(parser.parse_args(sys.argv[2:]), Job))
    if sys.argv[1:2] == ["session-cache"]:
        parser, _ = cache_parser("d5-freeze session-cache")
        sys.exit(cache_run(parser.parse_args(sys.argv[2:]), lambda work: Job(work, gain_fixture=True)))
    sys.exit(main(sys.argv[1:]))
'''


def command(index, filenames):
    # Share the tested CLI methods verbatim without shipping a builder, a
    # compiler fallback, paths to the checkout or a user-selectable build.
    parts = [PROLOGUE, inspect.getsource(safety),
             f"PREFIXES = {freeze.PREFIXES!r}", f"ARCHIVE = {ARCHIVE!r}", f"INDEX = {INDEX!r}",
             f"INDEX_HASH = {hashlib.sha256(index).hexdigest()!r}", f"INSTALLED = {tuple(sorted(filenames))!r}",
             inspect.getsource(freeze.read_report), RUNTIME]
    for name in ("worker", "unchanged", "copy_run", "inspect", "render", "incremental"):
        parts.append(inspect.getsource(getattr(freeze.Job, name)))
    parts.extend(inspect.getsource(func) for func in (freeze.check_edit, freeze.accuracy))
    # Share the session commands but keep the development argument parser outside the package.
    for name, module in (("session-cache", session_cache), ("effect-cache", effect_cache), ("archive", freeze_archive)):
        cache = inspect.getsource(module)
        start, end = f"# BEGIN standalone {name}", f"# END standalone {name}"
        require(cache.count(start) == cache.count(end) == 1 and cache.index(start) < cache.index(end),
                f"Unexpected {name} entry point")
        parts.append(cache.split(start)[1].split(end)[0])
    # Fail the build on a changed developer entry point instead of falling
    # back to an installed command that accepts external build paths.
    args = inspect.getsource(freeze.arguments)
    lines = [line for line in args.splitlines() if line.startswith('    parser.add_argument("--build",')]
    main = inspect.getsource(freeze.main)
    require(len(lines) == 1 and main.count("Job(opts.build, Path(work))") == 1, "Unexpected CLI entry point")
    parts += [args.replace(lines[0], ""), main.replace("Job(opts.build, Path(work))", "Job(Path(work))"), ENTRY]
    source = "\n".join(parts)
    require(all(word not in source for word in ("--build", "opts.build", "compile_worker", "from builder",
                                                "from safety", "from freeze", "import freeze", "freeze.Job", str(ROOT))),
            "Development dependency in launcher")
    compile(source, COMMAND, "exec")
    return source.encode()


def dependencies(path, env):
    """Report direct external ELF dependencies, never copy a system plugin directory."""
    dynamic = subprocess.check_output(["readelf", "-d", path], env=env, text=True)
    require("RPATH" not in dynamic and "RUNPATH" not in dynamic, f"Embedded search path in {path.name}")
    needed = re.findall(r"\(NEEDED\).*?\[([^]]+)\]", dynamic)
    require(all("/" not in name for name in needed), f"Embedded dependency path in {path.name}")
    return set(needed)


def payload(work, env):
    files = [work / "worker"]
    for folder in ("runtime", "bundled"):
        for path in (work / folder).rglob("*"):
            require(not path.is_symlink(), "Unexpected module link")
            if not path.is_dir():
                files.append(path)
    members = {}
    external = set()
    stream = io.BytesIO()
    total = 0
    with zipfile.ZipFile(stream, "w") as archive:
        for path in sorted(files):
            name = path.relative_to(work).as_posix()
            raw = read_file(path, 128 << 20)
            total += len(raw)
            require(total <= LIMIT, "Preview exceeds size limit")
            if path.suffix != ".ttl":
                require(raw.startswith(b"\x7fELF"), f"Unexpected runtime asset: {name}")
                external.update(dependencies(path, env))
            entry = zipfile.ZipInfo(name)
            entry.create_system = 3
            entry.external_attr = (stat.S_IFREG | 0o600) << 16
            archive.writestr(entry, raw, compress_type=zipfile.ZIP_DEFLATED, compresslevel=1)
            members[name] = dict(bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())
    blob = stream.getvalue()
    require(len(blob) <= LIMIT, "Compressed preview exceeds size limit")
    external -= {p.name for p in (work / "runtime").iterdir()}
    require(not any(name.startswith("libardour") for name in external), "Missing private Ardour library")
    return blob, members, sorted(external)


def notices():
    result = {"COPYING": read_file(ROOT / "COPYING")}
    for path in (Path("/usr/share/licenses/spdx/GPL-3.0-or-later.txt"), Path("/usr/share/common-licenses/GPL-3")):
        if path.is_file() and not path.is_symlink():
            result["COPYING-GPL3"] = read_file(path)
            break
    result["README.txt"] = (
        "DAW Lab D5. Локальная экспериментальная сборка для Linux x86-64.\n"
        "Переносите весь каталог. Нужны системный /usr/bin/python3, Landlock ABI 3+, доступный для запуска /tmp "
        "и совместимые системные библиотеки из manifest.json.\n"
        "Только синтетические данные. Открытие личных сессий и загрузка внешних эффектов не поддерживаются.\n"
        "./d5-freeze inspect\n"
        "./d5-freeze render --prefix expander,reverb --tail 3171 --signal chain\n"
        "./d5-freeze incremental --prefix expander,reverb --tail 3171 --checkpoint-blocks 320 "
        "--region 401 --region 463\n"
        "./d5-freeze session-cache inspect\n"
        "./d5-freeze session-cache bake --chain region-gain --region 2 --region 401\n"
        "./d5-freeze session-cache undo --receipt КОД_ИЗ_ПОЛЯ_undo_receipt\n"
        "./d5-freeze effect-cache inspect --tail 3171\n"
        "./d5-freeze effect-cache bake --prefix expander,reverb --tail 3171\n"
        "./d5-freeze effect-cache verify --receipt КОД_ИЗ_ПОЛЯ_receipt\n"
        "./d5-freeze effect-cache undo --receipt КОД_ИЗ_ПОЛЯ_receipt\n"
        "Для архива перейдите в каталог, где лежит папка D5, и выполните\n"
        "./D5/d5-freeze archive create --prefix expander,reverb --tail 3171 --archive voice.d5.zip\n"
        "./D5/d5-freeze archive verify --archive voice.d5.zip\n"
        "./D5/d5-freeze archive restore --archive voice.d5.zip --dest recovered\n"
        "Результат render сохраняется в новом временном каталоге. Путь указан в поле wav.\n"
        "Установщик и исходный проект не нужны. Комплект предназначен для локальной проверки.\n"
    ).encode()
    return result


def make_files(build):
    with directory(build):
        require(":" not in str(build), "Unsafe search path")
    with tempfile.TemporaryDirectory(prefix="d5-pack-", dir="/tmp") as name:
        work = Path(name)
        env = dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=work, TMPDIR=work)
        freeze.stage_plugins(build, work / "bundled")
        core = builder.compile_worker(ROOT, build, work / "worker", env)
        blob, members, needed = payload(work, env)
    files = notices()
    index = dict(format="d5-linux-preview-v1", core=core, fixture="synthetic", bytes=len(blob),
                 sha256=hashlib.sha256(blob).hexdigest(), members=members, system_needed=needed,
                 notices={key: hashlib.sha256(value).hexdigest() for key, value in files.items()})
    files[INDEX] = (json.dumps(index, indent=2, sort_keys=True) + "\n").encode()
    files[ARCHIVE] = blob
    files[COMMAND] = command(files[INDEX], [*files, COMMAND])
    return files


def smoke(launcher):
    with tempfile.TemporaryDirectory(prefix="d5-smoke-", dir="/tmp") as folder:
        env = dict(PATH=folder, HOME=folder, LC_ALL="C")
        result = subprocess.run([launcher, "inspect"], cwd=folder, env=env, text=True,
                                capture_output=True, timeout=130)
        require(result.returncode == 0, f"Preview check failed: {result.stderr[-1500:]}")
        report = json.loads(result.stdout)
        require(report["status"] == "ready" and report["regions"] == 500 and report["dry_session_unchanged"] and
                report["fixture"] == "synthetic" and report["wav"] is None, "Incomplete preview check")


def install(files, destination, parent):
    # Stage beside the final name. renameat2 with RENAME_NOREPLACE cannot
    # overwrite even an empty directory created concurrently.
    staging = ".d5-stage-" + secrets.token_hex(12)
    path = destination.parent / staging
    os.mkdir(staging, 0o700, dir_fd=parent)
    try:
        for name, data in files.items():
            write_new(path / name, data)
        (path / COMMAND).chmod(0o700)
        smoke(path / COMMAND)
        libc = ctypes.CDLL(None, use_errno=True)
        require(hasattr(libc, "renameat2"), "Linux renameat2 required")
        if libc.renameat2(parent, os.fsencode(staging), parent, os.fsencode(destination.name), 1):
            code = ctypes.get_errno()
            raise OSError(code, os.strerror(code), destination.name)
    except BaseException:
        with directory(path) as folder:
            for name in files:
                try:
                    os.unlink(name, dir_fd=folder)
                except FileNotFoundError:
                    pass
        os.rmdir(staging, dir_fd=parent)
        raise


def ship(build, destination):
    destination = destination.absolute()
    require(destination.name not in ("", ".", ".."), "Choose a new directory name")
    with directory(destination.parent) as parent:
        try:
            os.stat(destination.name, dir_fd=parent, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            raise FileExistsError("Destination already exists")
        files = make_files(build.absolute())
        install(files, destination, parent)
    return dict(status="ready", fixture="synthetic", command=str(destination / COMMAND),
                archive_bytes=len(files[ARCHIVE]), sha256=hashlib.sha256(files[ARCHIVE]).hexdigest())


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--build", type=Path, required=True, help="Trusted, complete in-tree Linux Waf build")
    parser.add_argument("--dest", type=Path, required=True, help="New directory under an existing parent")
    args = parser.parse_args(argv)
    try:
        print(json.dumps(ship(args.build, args.dest), sort_keys=True))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError, zipfile.BadZipFile) as error:
        print(f"Refused: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
