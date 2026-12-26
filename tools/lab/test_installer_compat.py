#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a headless installer check. Only the read-only Python helper and local fakes run."""
import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE / "distribution")]
from test_plugin_dialog import flags
import test_launch_windows as fixture
from test_windows_vst import put, pe
import compat_check


def build_dialog(build, root):
    policy = Path("libs/ardour").resolve()
    tk = build / "libs/tk"
    libraries = [tk / name for name in ("ytkmm", "ydkmm", "ytk", "ydk", "ydk-pixbuf", "ztkmm", "ztk")]
    libs = shlex.split(subprocess.check_output(
        ["pkg-config", "--libs", "pangomm-1.4", "giomm-2.4"], text=True))
    test = root / "test"
    cmd = [*flags(build, policy), str(HERE / "test_installer_compat.cc"), str(policy / "lab_plugin_policy.cc"),
           *(d / f"lib{d.name}.so" for d in libraries), *libs, "-o", test]
    subprocess.run(cmd, check=True, env={"HOME": str(root), "TMPDIR": str(root), "PATH": "/usr/bin:/bin"})
    return test, os.pathsep.join(map(str, libraries))


def run(build, root):
    test, library_path = build_dialog(build, root)
    case = fixture.StudioTests()
    make = tempfile.TemporaryDirectory
    with patch.object(tempfile, "TemporaryDirectory", side_effect=lambda: make(dir=root, prefix="Тест установки ")):
        case.setUp()
    try:
        helper = case.lib / "dawlab-compat-check"
        env = {"HOME": str(case.home), "XDG_DATA_HOME": str(case.base / "other"),
               "DAWLAB_WINDOWS_DATA_HOME": str(case.data), "WINEPREFIX": "/unwanted",
               "PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "LD_LIBRARY_PATH": library_path,
               "G_DEBUG": "fatal-criticals"}
        put(case.lib / "dawlab-installer", b"inert installer stub", False)

        def invoke(mode, *expected):
            before = fixture.snapshot(case.base)
            result = subprocess.run([test, case.base, mode], cwd=case.base, env=env, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.PIPE, timeout=9, check=True, text=True)
            after = fixture.snapshot(case.base)
            if mode == "close":
                assert not result.stdout
                after.pop((case.lib / "pid").relative_to(case.base))
            else:
                report = json.loads(result.stdout)
                body = report["title"] + "\n" + report["text"]
                assert all(item in body for item in expected), (mode, body)
            assert before == after, mode

        invoke("absent", "Проверка окружения недоступна")
        put(helper, Path(compat_check.__file__).read_bytes(), True)
        invoke("default", "Префикс ещё не создан", str(case.prefix), "Найдены файлы моста",
               "Wine и установщик не запускались", "DXVK выключен")
        assert not case.prefix.exists()
        for folder, names in (("dxvk", compat_check.DXVK), ("vkd3d-proton", compat_check.VKD3D)):
            for name in names:
                put(case.root / f"runtime/{folder}/x64/{name}.dll", pe())
        invoke("flags", "DXVK включён", "VKD3D-Proton включён", "Префикс ещё не создан")
        case.prefix = case.base / "compatdata/1/pfx"
        case.wine = case.base / "Proton Test/proton"
        with patch.object(subprocess, "Popen", side_effect=AssertionError("unexpected setup program")):
            case.revision()
        installer = case.base / "Установка '$HOME' & (1).EXE"
        put(installer, b"MZ inert")
        invoke("proton", "Файлы окружения проверены", "Метка версии префикса Proton", "test-1",
               "Proton может обновить", str(case.prefix), "остаются без изменений")
        (case.bridge / "yabridgectl").rename(case.base / "withheld")
        invoke("proton", "Проверьте мост Windows VST", "Проверьте комплект Windows VST")
        installer.write_bytes(b"wrong")
        invoke("proton", "Проверьте выбранное окружение", "отсутствует заголовок MZ")
        helper.rename(case.base / "script")
        helper.symlink_to(case.base / "script")
        invoke("link", "Проверка окружения недоступна")
        helper.unlink()
        bad = "Не удалось прочитать результат"
        reply = dict(schema=1, dry_run=True, ok=False, ready=False, code="installer", message="broken")
        for mode, source, expected in (("malformed", 'print("{")', bad),
                                      ("inconsistent", f"print({json.dumps(reply)!r})", bad),
                                      ("not-dry", f"print({json.dumps(dict(reply, dry_run=False))!r})\nraise SystemExit(1)", bad),
                                      ("oversize", 'print("x"*300000)', "Проверка окружения недоступна"),
                                      ("close", 'import signal\np=Path(__file__).parent\n'
                                       '(p/"tmp").write_text(str(os.getpid()))\n'
                                       '(p/"tmp").rename(p/"pid")\nsignal.alarm(7)\nsignal.pause()', "")):
            put(helper, ("#!/usr/bin/python3 -IB\nimport os\nfrom pathlib import Path\n"
                         'assert "WINEPREFIX" not in os.environ and "LD_LIBRARY_PATH" not in os.environ\n'
                         + source + "\n").encode(), True)
            invoke(mode, expected)
            helper.unlink()
    finally:
        case.doCleanups()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--build", type=Path, default=HERE.parents[1] / "build")
    opts = cli.parse_args()
    build = opts.build.resolve(strict=True)
    os.chdir(HERE.parents[1])
    with tempfile.TemporaryDirectory(prefix="lab-compat-") as tmp:
        run(build, Path(tmp).resolve())
    print("PASS  installer preflight, flags, Proton, missing bridge, malformed reports and async cancellation")
