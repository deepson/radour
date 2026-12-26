#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Only runs inside the synthetic test root. No configurable executable."""
import hashlib
import os
from pathlib import Path
import runpy
import sys


def dispatch():
    if (Path(__file__) != Path("/lab/router/wine") or os.getenv("PATH") != "/lab/router"
            or os.getenv("LAB_MOCK") != "1" or "WINELOADER" in os.environ or "WINESERVER" in os.environ):
        raise SystemExit(127)
    api = runpy.run_path("/lab/runtime_plan.py")
    require = api["require"]
    prefix = os.environ.get("WINEPREFIX")
    require(prefix in ("/lab/pfx A", "/lab/pfx B"), "Неизвестный префикс")
    dll = None
    if sys.argv[1:] != ["--version"]:
        require(len(sys.argv) == 6 and sys.argv[1:3] == ["/lab/data/yabridge/yabridge-host.exe.so", "VST2"]
                and sys.argv[5] == str(os.getppid()), "Неизвестный вызов")
        dll = sys.argv[3]
        require(dll == prefix + "/drive_c/Program Files/Keys.dll", "Изменилась цель")
        require(os.environ.get("WINEDLLPATH") == "/lab/data/yabridge:", "Другой хост")
    reports = api["read"](Path("/lab/profiles.json"))
    files = api["read"](Path("/lab/pins.json"))
    values = api["child_environment"](reports, files, os.environ["LAB_PIN"], prefix, dll=dll)
    # Only the two test ELF files built for this run, inside the read-only
    # mount, can be reached. The server is a data marker, never executed.
    binary = values["WINELOADER"]
    require(binary in ("/lab/runtime A/bin/wine", "/lab/runtime B/bin/wine")
            and values["WINESERVER"] == binary + "server", "Чужой комплект")
    for name in (binary, binary + "server", prefix + "/drive_c/Program Files/Keys.dll"):
        file = Path(name)
        require(file.resolve(strict=True) == file and file.is_file()
                and hashlib.sha256(file.read_bytes()).hexdigest() == files[name], "Подмена файла")
    if dll:
        values["WINEDLLPATH"] = "/lab/data/yabridge"
    os.execve(binary, [binary, *sys.argv[1:]], values)


if __name__ == "__main__":
    try:
        dispatch()
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(error, file=sys.stderr)
        raise SystemExit(127)
