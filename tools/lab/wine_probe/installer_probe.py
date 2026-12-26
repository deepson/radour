#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify the bundled installer with one fixed, locally compiled console fixture."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("studio_runtime", Path(__file__).with_name("studio_runtime.py"))
studio_runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(studio_runtime)
spec = importlib.util.spec_from_file_location("dawlab_runner", HERE / "runner.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
require = runner.require

HELPER = "lib/ardour9/dawlab-installer"
PREVIOUS = "086b20eda57821a9e279a45b173daf6cd08e6ef991ca9042f275bf11f29b879d"
HELPER_SHA = "070af9497c02908c68fc0e01be3a781f57be176e4ccba17ef708094df79193d7"
LEGACY = "07aa911a70e368f2560b50c9ab4fddd6bce76de9725d303da60423a09c835fc1"
NAMED = {"dawlab-compat-check": "75f12dbd0d94ebe7f4a0fb9b944158aee6363ab4c2b6d3c661bb118c8e69e620",
         "dawlab-windows-vst": "fd8a9a24fa0d77d30ae513dff60720f197be34c1733a6f8b28b7690f3434d1b3"}
PE_SHA = "ecb90ef51c918d0137f108766a567da1d174e8f038fa3013bcf2a8ccca6046af"
EXE = "/probe/Проверка установки/Установщик DAW Lab.exe"
PREFIX = "/profile/Проверка префикса"
MARKER = "Маркер DAW Lab.txt"
PAYLOAD = b"DAW Lab installer probe v1\n"
COMPILER = "/usr/bin/x86_64-w64-mingw32-gcc"
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"}

# No path or installer options come from stdin. C and E must exit before
# CreateFileW. I uses CREATE_NEW even when the caller repeats the request.
SOURCE = r"""
#include <windows.h>
#include <wchar.h>

static int reply(const char *msg, int status)
{
    DWORD written, size = (DWORD)lstrlenA(msg);
    return WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), msg, size, &written, NULL)
           && written == size ? status : 91;
}

int wmain(int argc, wchar_t **argv)
{
    static const wchar_t exe[] = L"Z:\\probe\\Проверка установки\\Установщик DAW Lab.exe";
    static const wchar_t cwd[] = L"Z:\\probe\\Проверка установки";
    static const char contents[] = "DAW Lab installer probe v1\n";
    wchar_t path[MAX_PATH];
    char action;
    DWORD count;
    if (argc != 1 || (lstrcmpiW(argv[0], exe) != 0 &&
                      lstrcmpW(argv[0], L"/probe/Проверка установки/Установщик DAW Lab.exe") != 0))
        return 81;
    if (GetModuleFileNameW(NULL, path, MAX_PATH) != ARRAYSIZE(exe)-1 || lstrcmpiW(path, exe))
        return 82;
    if (GetCurrentDirectoryW(MAX_PATH, path) != ARRAYSIZE(cwd)-1 || lstrcmpiW(path, cwd))
        return 83;
    if (GetEnvironmentVariableW(L"ARDOUR_DATA_PATH", NULL, 0) ||
        GetEnvironmentVariableW(L"LV2_PATH", NULL, 0) ||
        GetEnvironmentVariableW(L"GTK_PATH", NULL, 0) ||
        GetEnvironmentVariableW(L"LAB_PROBE", NULL, 0))
        return 84;
    if (!ReadFile(GetStdHandle(STD_INPUT_HANDLE), &action, 1, &count, NULL) || count != 1)
        return 85;
    if (action == 'C')
        return reply("cancel\n", ERROR_CANCELLED);
    if (action == 'E')
        return reply("error\n", 37);
    if (action != 'I')
        return 86;
    HANDLE marker = CreateFileW(L"C:\\Маркер DAW Lab.txt", GENERIC_WRITE, 0, NULL,
                                CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (marker == INVALID_HANDLE_VALUE)
        return GetLastError() == ERROR_FILE_EXISTS ? reply("repeat\n", 0) : 87;
    BOOL ok = WriteFile(marker, contents, sizeof(contents)-1, &count, NULL);
    if (!CloseHandle(marker) || !ok || count != sizeof(contents)-1)
        return 88;
    return reply("created\n", 0);
}
"""


def compile_fixture(temp):
    (temp / "probe.c").write_text(SOURCE, encoding="utf-8")
    cmd = [COMPILER, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-finput-charset=UTF-8",
           "-municode", "-mconsole", "-static-libgcc", "-s", "-Wl,--no-insert-timestamp",
           "probe.c", "-o", "probe.exe"]
    subprocess.run(cmd, check=True, timeout=60, cwd=temp, stdin=subprocess.DEVNULL,
                   env={**ENV, "HOME": str(temp), "TMPDIR": str(temp), "SOURCE_DATE_EPOCH": "0"})
    image = temp / "probe.exe"
    runner.regular(image)
    require(runner.sha(image) == PE_SHA, "unknown MinGW build of the console fixture")
    image.chmod(0o444)


# This is a private script inside bwrap, never a command-line mode on the host.
DRIVER = r'''
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys


def check(ok, why):
    if not ok:
        raise ValueError(why)


def exercise(environment):
    prefix = Path(PREFIX)
    profile = prefix.parent
    drive = prefix / "drive_c"
    marker = drive / MARKER
    missing = profile / "Нет префикса"
    bait = profile / "Чужой префикс"
    default = profile / "share/dawlab9/windows/default/pfx"
    check(environment["WINEPREFIX"] == PREFIX and not prefix.is_symlink(), "wrong boot prefix")
    check(stat.S_ISDIR(drive.lstat().st_mode) and
          (prefix / "dosdevices/c:").resolve(strict=True) == drive, "unexpected C: mapping")
    check(not os.path.lexists(marker), "marker already present")

    # The installed helper must replace these paths and discard the canaries.
    env = dict(environment, WINEPREFIX=str(bait), WINELOADER="/missing/loader", WINESERVER="/missing/server",
               LAB_PROBE="leak", ARDOUR_DATA_PATH="/unused", GTK_PATH="/unused", LV2_PATH="/unused")
    rows = []
    first = None
    for phase, action in (("missing", b"I"), ("cancel", b"C"), ("error", b"E"),
                          ("created", b"I"), ("repeat", b"I")):
        target = missing if phase == "missing" else prefix
        cmd = [HELPER, "--exe", EXE, "--prefix", str(target)]
        result = subprocess.run(cmd, input=action, env=env, capture_output=True, timeout=60)
        print(phase, result.returncode, result.stdout, result.stderr[-2048:], file=sys.stderr, flush=True)
        if phase == "missing":
            check(not result.stdout and "Сначала подготовьте префикс".encode() in result.stderr,
                  "wrong failure for missing prefix")
        else:
            check(result.stdout == (phase + "\n").encode(), "unexpected fixture output")
        check(not any(os.path.lexists(p) for p in (missing, bait, default, profile / ".wine")),
              "unexpected prefix created")
        digest = None
        if phase in ("created", "repeat"):
            st = marker.lstat()
            check(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_size == len(PAYLOAD), "wrong marker")
            data = marker.read_bytes()
            check(data == PAYLOAD, "wrong marker contents")
            digest = hashlib.sha256(data).hexdigest()
            stamp = (st.st_dev, st.st_ino, st.st_mtime_ns, st.st_ctime_ns, digest)
            if phase == "created":
                first = stamp
            else:
                check(stamp == first, "repeat replaced or modified the marker")
        else:
            check(not os.path.lexists(marker), "unexpected write before installation")
        rows.append([phase, result.returncode, digest])

    subprocess.run([environment["WINESERVER"], "-w"], check=True, timeout=30, stdout=sys.stderr)
    if NAMED_TEST:
        name = "Диктор_2"
        other = profile / "share/dawlab9/windows/named" / name / "pfx"
        member = other / "drive_c" / MARKER
        config = other / ".dawlab-wine.json"
        check(not os.path.lexists(other.parent), "named path already present")
        base = [HELPER, "--exe", EXE, "--prefix", str(other)]
        create = base + ["--prepare-named", name]
        first_other = None
        for phase, cmd, code, output in (("named", create, 0, b"created\n"),
                                         ("reserved", create, 2, b""),
                                         ("existing", base, 0, b"repeat\n")):
            result = subprocess.run(cmd, input=b"I", env=env, capture_output=True, timeout=220)
            print(phase, result.returncode, result.stdout, result.stderr[-2048:], file=sys.stderr, flush=True)
            check(result.stdout == output and result.returncode == code, "unexpected named outcome")
            info = json.loads(config.read_bytes())
            check(info == {"wine": environment["WINELOADER"], "prefix": str(other), "dlls": {}},
                  "wrong prefix identity")
            st = member.lstat()
            current = (st.st_dev, st.st_ino, st.st_mtime_ns, st.st_ctime_ns, hashlib.sha256(member.read_bytes()).hexdigest())
            check(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and current[:2] != first[:2]
                  and current[-1] == first[-1] and first_other in (None, current), "wrong named marker")
            first_other = current
            old = marker.lstat()
            check((old.st_dev, old.st_ino, old.st_mtime_ns, old.st_ctime_ns) == first[:4]
                  and marker.read_bytes() == PAYLOAD, "original marker changed")
            check(not any(os.path.lexists(p) for p in (missing, bait, default, profile / ".wine")),
                  "unexpected extra prefix created")
            rows.append([phase, code, current[-1]])
        subprocess.run([environment["WINESERVER"], "-w"], env=dict(environment, WINEPREFIX=str(other)),
                       check=True, timeout=30, stdout=sys.stderr)
    return rows


if __name__ == "__main__":
    print(json.dumps(exercise(os.environ)))
'''


def driver_source(named=False):
    values = {"NAMED_TEST": named, "HELPER": "/studio/" + HELPER, "PREFIX": PREFIX, "EXE": EXE,
              "MARKER": MARKER, "PAYLOAD": PAYLOAD}
    return "".join(f"{key} = {value!r}\n" for key, value in values.items()) + DRIVER


def sandbox(temp, named=False, checked=False):
    # Reuse the runner's private system mounts through Xvfb. No bridge,
    # plugin, arbitrary host path, or writable host mount is needed here.
    base = runner.sandbox(temp, "isolated", 128, 128)
    cmd = base[:base.index("/xvfb") + 1]
    require(cmd[-3:] == ["--ro-bind", str(temp / "Xvfb"), "/xvfb"]
            and cmd[0] == "/usr/bin/bwrap" and "--unshare-all" in cmd and "--clearenv" in cmd
            and "--bind" not in cmd and "--" not in cmd, "runner mount layout changed")
    for src, dst in (("runtime/wine", "/studio/runtime/wine"), ("installer", "/studio/" + HELPER),
                     ("probe.exe", EXE), ("driver.py", "/probe/driver.py")):
        cmd += ["--ro-bind", str(temp / src), dst]
    if named:
        for name in NAMED:
            cmd += ["--ro-bind", str(temp / name), "/studio/lib/ardour9/" + name]
        cmd += ["--ro-bind", str(temp / "runtime/yabridge"), "/studio/runtime/yabridge"]
    elif checked:
        cmd += ["--ro-bind", str(temp / "dawlab-compat-check"), "/studio/lib/ardour9/dawlab-compat-check"]
    cmd += ["--chdir", "/probe"]
    env = {**ENV, "HOME": "/profile", "XDG_DATA_HOME": "/profile/share",
           "XDG_RUNTIME_DIR": "/profile/run", "XDG_CACHE_HOME": "/profile/cache",
           "XDG_CONFIG_HOME": "/profile/config", "WINEPREFIX": PREFIX,
           "WINELOADER": "/studio/runtime/wine/bin/wine", "WINESERVER": "/studio/runtime/wine/bin/wineserver",
           "WINEDEBUG": "-all", "WINEDLLOVERRIDES": "mscoree,mshtml,winemenubuilder.exe=",
           "DISPLAY": ":3", "OPENSSL_CONF": "/dev/null"}
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    boot, cut, _ = runner.BOOT.partition("/runtime/wine/bin/wine wineboot.exe -i")
    require(cut and "-nolisten tcp" in boot and "test -S /tmp/.X11-unix/X3" in boot,
            "runner display setup changed")
    boot += r"""
test ! -e "$WINEPREFIX"
"$WINELOADER" wineboot.exe -i >&2
"$WINESERVER" -w >&2
test -f "$WINEPREFIX/system.reg"
exec /usr/bin/python3 -IB /probe/driver.py
"""
    return cmd + ["--", "/bin/bash", "-euc", boot, "installer-probe"]


def verify(stdout, named=False):
    rows = json.loads(stdout)
    sha = hashlib.sha256(PAYLOAD).hexdigest()
    # Wine returns the low byte of Win32 ERROR_CANCELLED via Unix wait status.
    expected = [["missing", 2, None], ["cancel", 1223 & 255, None], ["error", 37, None],
                ["created", 0, sha], ["repeat", 0, sha]]
    if named:
        expected += [["named", 0, sha], ["reserved", 2, sha], ["existing", 0, sha]]
    require(rows == expected and all(type(row[1]) is int for row in rows), "installer sequence differs")
    return rows


def probe(studio, xvfb, out, execute=False, named=False):
    studio = studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio), "choose an output outside Studio")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as directory:
        temp = Path(directory)
        installer = studio / HELPER
        require(stat.S_IMODE(runner.regular(installer).st_mode) == 0o755, "wrong installer mode")
        actual = runner.sha(installer)
        pin = actual if actual == LEGACY or (not named and actual == PREVIOUS) else HELPER_SHA
        runner.stage(installer, temp / "installer", pin, 0o755)
        if named:
            for name, digest in NAMED.items():
                runner.stage(installer.parent / name, temp / name, digest, 0o755)
        elif pin == HELPER_SHA:
            name = "dawlab-compat-check"
            runner.stage(installer.parent / name, temp / name, NAMED[name], 0o755)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        files = studio_runtime.runtime(studio, temp)
        compile_fixture(temp)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "driver.py").write_text(driver_source(named), encoding="utf-8")
        cmd = sandbox(temp, named, checked=pin == HELPER_SHA)
        result = {"schema": 1, "executed": False, "cases": [], "runtime_files": files,
                  "runtime_sha256": runner.sha(studio / "share/dawlab/runtime.json"), "packages": studio_runtime.packages(studio),
                  "installer_sha256": pin, "named_helpers": NAMED if named else {}, "xvfb_sha256": runner.XVFB_SHA,
                  "fixture_sha256": PE_SHA, "source_sha256": runner.sha(temp / "probe.c"),
                  "driver_sha256": runner.sha(temp / "driver.py"), "prefix": PREFIX, "exe": EXE}
        if execute:
            with (out / "probe.log").open("xb") as log:
                process = subprocess.run(cmd, stdin=subprocess.DEVNULL, env=ENV, cwd=temp, timeout=360,
                                         stdout=subprocess.PIPE, stderr=log, check=True)
            result["cases"] = verify(process.stdout, named)
            result["executed"] = True
        (out / "report.json").write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
        return result


def options(args=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--studio", type=Path, required=True, help="assembled Studio root")
    parser.add_argument("--xvfb", type=Path, required=True, help="pinned Xvfb executable")
    parser.add_argument("--out", type=Path, required=True, help="new directory outside Studio")
    parser.add_argument("--named", action="store_true", help="also create a second disposable named prefix")
    parser.add_argument("--execute", action="store_true", help="run the fixed fixture in bwrap after verification")
    return parser.parse_args(args)


if __name__ == "__main__":
    try:
        report = probe(**vars(options()))
        print(json.dumps({key: report[key] for key in ("executed", "runtime_files", "cases")}))
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"installer_probe: {error}")
