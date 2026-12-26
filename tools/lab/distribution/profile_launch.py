#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only CLI and scoped Python API for one trusted native host per VST profile."""
import argparse
from contextlib import contextmanager, ExitStack
from dataclasses import dataclass
import fcntl
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import tomllib

if __name__ == "__main__":
    # -I drops the script directory. Import the installed sibling, never
    # a helper selected by --root or by the profile. Keep previews read-only.
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(Path(__file__).resolve().parent))

if __package__:
    from . import windows_vst as vst
else:
    import windows_vst as vst


HOST = "lib/ardour9/dawlab-profile-host"
LIMIT = 16 * 1024 * 1024
PRIVATE = {"HOME": "home", "XDG_DATA_HOME": "data", "XDG_CONFIG_HOME": "config",
           "XDG_CACHE_HOME": "cache", "XDG_STATE_HOME": "state",
           "XDG_RUNTIME_DIR": "run", "TMPDIR": "tmp"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def path_of(value):
    require(isinstance(value, (str, Path)), "Нужен абсолютный путь")
    path = Path(value)
    require(path.is_absolute() and ".." not in path.parts and not str(path).startswith("//")
            and ":" not in str(path) and str(path).isprintable() and str(path) == str(value),
            f"Недопустимый путь {value!r}")
    return vst.plain(path)


def private(folder):
    info = path_of(folder).stat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
            and stat.S_IMODE(info.st_mode) == 0o700, f"Нужен личный каталог 0700 {folder}")
    return str(folder)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"Повторный ключ в profile.json {key!r}")
        result[key] = value
    return result


def read_profile(folder, expected):
    private(folder)
    path = folder / "profile.json"
    vst.regular(path)
    info = path.stat()
    require(info.st_uid == os.getuid() and not info.st_mode & 0o022,
            "Нужен собственный профиль без записи для группы и остальных")
    with path.open("rb") as stream:
        raw = stream.read(LIMIT + 1)
    require(len(raw) <= LIMIT, "Слишком большой profile.json")
    checksum = hashlib.sha256(raw).hexdigest()
    require(expected is None or expected == checksum, f"Изменилась ревизия профиля {folder}")
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    require(isinstance(data, dict) and isinstance(data.get("environment"), dict),
            "Нужен profile.json из windows_vst sync")
    return data, checksum


def check_routes(folder, scan, targets):
    # inspect_profile checks the set of linked targets and chainloader hashes.
    # Also require a one-to-one, format-preserving mapping. A group name in
    # yabridge.toml can opt into a shared Wine host even for distinct wrappers.
    remaining = set(targets)
    parents = set()
    for kind, location in scan.items():
        for wrapper in Path(location).rglob("*.so"):
            if kind == "vst2":
                link = wrapper.with_suffix(".dll")
            else:
                link = wrapper.parent.parent / "x86_64-win" / (wrapper.stem + ".vst3")
            target = link.resolve(strict=True)
            require(str(target) in remaining and target.suffix.lower() == link.suffix,
                    f"Повторная цель или другой формат обёртки {wrapper}")
            remaining.remove(str(target))
            for parent in wrapper.parents:
                parents.add(parent)
                if parent == folder:
                    break
    require(not remaining, "Не найдены все обёртки профиля")
    for parent in parents:
        path = parent / "yabridge.toml"
        if os.path.lexists(path):
            vst.regular(path)
            require(path.stat().st_size <= LIMIT, f"Слишком большой файл {path}")
            with path.open("rb") as stream:
                options = tomllib.load(stream)
            require(all(isinstance(v, dict) and "group" not in v for v in options.values()),
                    f"Для отдельных хостов исключите группировку в {path}")


def process_spec(root, folder, expected=None):
    data, checksum = read_profile(folder, expected)
    require(data.get("root") == str(root) and data.get("profile") == str(folder),
            "Профиль перенесён или относится к другой установке")
    saved = data["environment"]
    prefix = path_of(saved.get("WINEPREFIX"))
    loader = path_of(saved.get("WINELOADER"))
    path_of(saved.get("WINESERVER"))
    args = argparse.Namespace(root=root, profile=folder, command="status",
                              prefix=prefix, wine=None, proton=None, loader=None)
    if "proton" in data:
        require(isinstance(data["proton"], dict), "Повреждён раздел Proton")
        args.proton = path_of(data["proton"].get("script"))
        args.loader = loader
        require("compatdata" not in folder.parts and not folder.is_relative_to(prefix.parent)
                and not folder.is_relative_to(args.proton.parent),
                "Профиль должен храниться отдельно от Proton и compatdata")
    elif (root / "runtime/wine/bin/wine").resolve() != loader:
        args.wine = loader

    selected = vst.runtime(args)
    meta = vst.prefix_check(prefix)
    require(not meta or meta.get("wine") == str(loader), "Префикс подготовлен другим Wine")
    checked = vst.inspect_profile(args, selected)
    require(vst.digest(folder / "profile.json") == checksum, "Профиль изменился во время проверки")
    require(type(data.get("plugins")) is int and isinstance(data.get("targets"), list)
            and len(data["targets"]) == checked["plugins"],
            "Повторные цели или ошибочное число плагинов")
    check_routes(folder, checked["scan"], data["targets"])

    # Reconstruct a minimal environment. Do not copy os.environ or feed a
    # profile-provided mapping, shell expression or PATH to the child.
    env = {key: private(folder / name) for key, name in PRIVATE.items()}
    env.update(selected.environment(prefix, meta["dlls"] if meta else {}))
    _, _, bridge = vst.bridge_files(root)
    env.update(LANG="C.UTF-8", LC_ALL="C.UTF-8",
               PATH=os.pathsep.join((str(bridge.parent), str(loader.parent), "/usr/bin", "/bin")))
    return {
        "profile": str(folder), "sha256": checksum, "environment": env,
        "argv": [str(root / HOST), "--profile-v1", str(folder / "profile.json"),
                 "--sha256", checksum],
        "cwd": str(folder), "report_directory": env["XDG_STATE_HOME"],
        "plugins": checked["plugins"], "scan": checked["scan"],
    }


def plan(root, profiles, *, approvals=None):
    """Build the whole batch before permitting any child or report creation."""
    vst.platform_check()
    root = path_of(root)
    require(1 <= len(profiles) <= 16, "Укажите от 1 до 16 профилей")
    occupied = [root]
    jobs = []
    for item in profiles:
        folder = path_of(item)
        if folder.name == "profile.json" and folder.is_file():
            folder = folder.parent
        expected = None
        if approvals is not None:
            expected = approvals[item]
            require(isinstance(expected, str), "Нужна доверенная SHA-256 профиля")
        job = process_spec(root, folder, expected)
        for directory in (folder, Path(job["environment"]["WINEPREFIX"])):
            vst.outside_prefixes(directory)
            require(all(not directory.is_relative_to(p) and not p.is_relative_to(directory)
                        for p in occupied), f"Повторный или вложенный профиль, префикс или Studio {directory}")
            occupied.append(directory)
        jobs.append(job)
    return jobs


def preview(root, profiles):
    jobs = plan(root, profiles)
    return {"schema": 1, "dry_run": True, "processes": jobs,
            "host_present": Path(jobs[0]["argv"][0]).is_file(),
            "limits": "План отдельных процессов. Подлинность хоста и загрузка плагинов не проверены."}


@dataclass(frozen=True)
class Host:
    profile: Path
    report: Path
    process: subprocess.Popen


def lock(stack, folder):
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    stack.callback(os.close, fd)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError as error:
        raise ValueError(f"Профиль или префикс занят {folder}") from error


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


@contextmanager
def hosts(root, approved, *, host_sha256):
    """Bridge only. Pin trusted profile revisions and the independently trusted
    native host. The owner must keep this scope alive for the entire session.
    """
    require(isinstance(approved, dict), "Нужны пути профилей и их утверждённые SHA-256")
    jobs = plan(root, list(approved), approvals=approved)
    binary = path_of(jobs[0]["argv"][0])
    vst.elf(binary, executable=True)
    with ExitStack() as stack:
        # Bind execution to the open file we hash, including on replacement.
        executable = stack.enter_context(binary.open("rb"))
        require(not os.fstat(executable.fileno()).st_mode & 0o022
                and hashlib.file_digest(executable, "sha256").hexdigest() == host_sha256,
                "Хост не совпадает с доверенной поставкой или доступен для записи другим")
        for job in jobs:
            lock(stack, job["profile"])
            lock(stack, job["environment"]["WINEPREFIX"])

        running = []
        for job in jobs:
            folder = Path(job["profile"])
            require(vst.digest(folder / "profile.json") == job["sha256"],
                    f"Перед запуском изменился профиль {folder}")
            with tempfile.NamedTemporaryFile(dir=job["report_directory"], prefix="host-",
                                             suffix=".log", delete=False) as report:
                header = {"schema": 1, "profile": str(folder), "sha256": job["sha256"]}
                report.write((json.dumps(header) + "\n").encode())
                report.flush()
                fd = executable.fileno()
                process = subprocess.Popen(
                    job["argv"], executable=f"/proc/self/fd/{fd}", pass_fds=(fd,),
                    env=job["environment"], cwd=folder, shell=False,
                    stdin=subprocess.DEVNULL, stdout=report, stderr=subprocess.STDOUT,
                    close_fds=True,
                )
                stack.callback(stop, process)
                running.append(Host(folder, Path(report.name), process))
                require(process.poll() is None, f"Хост завершился при запуске. Отчёт {report.name}")
        yield tuple(running)


def main(argv=None):
    parser = argparse.ArgumentParser(description="План отдельных VST-хостов без запуска и записи",
                                     allow_abbrev=False)
    parser.add_argument("--root", required=True, help="Корень Studio")
    parser.add_argument("--profile", required=True, action="append",
                        help="Каталог ревизии или profile.json, можно повторять")
    parser.add_argument("--dry-run", action="store_true", help="Единственный режим CLI, включён всегда")
    args = parser.parse_args(argv)
    try:
        result = preview(args.root, args.profile)
    except (ValueError, OSError, RuntimeError, vst.Problem) as error:
        print(json.dumps({"schema": 1, "dry_run": True, "error": str(error)}, ensure_ascii=False))
        return 1
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
