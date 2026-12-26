#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""One-shot launcher for a reviewed EQ10Q Stereo UI, without changing Studio."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys

HERE = Path(__file__).resolve().parent
BUNDLE = "dawlab-eq10q-ui.lv2"
BANK = "sapistaEQv2.lv2"
OVERLAY = "2c813343dc96836f2a2ce4d96ef4bd01545a8579f384ef32c771904c8f758e8d"
START = "69c51d4a22fc10d3dc6e41f16f4a912c9bb4e9144065da7cde4747ac6a8fb6a1"
PORTS = "34940fa43eb9f4f9bb6e022a0b5f4c3c33fc01d78223bb1a35cf638a9e40550e"
MANIFEST = "c9ed98eaf4e4067365029557bfa58cbea6c10be4439c50a985d2e20e2e6cbcc1"
LOADER = "/lib64/ld-linux-x86-64.so.2"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def checked(path, digest):
    require(path.is_file() and path.resolve() == path, f"Нужен обычный файл {path}")
    data = path.read_bytes()
    require(hashlib.sha256(data).hexdigest() == digest, f"Не совпала контрольная сумма {path.name}")
    return data


def studio(parent):
    boxes = [p for p in parent.iterdir() if re.fullmatch(r"DAW-Lab-Linux(?:-[0-9]+)?", p.name)
             and not p.is_symlink() and p.is_dir()]
    require(len(boxes) == 1, "Нужна одна соседняя сборка DAW Lab. Выберите папку через --studio.")
    checked(boxes[0] / "start.sh", START)
    return boxes[0]


def validate(kit, overlay):
    require(not any(c in str(overlay) + str(kit) for c in ":;\n\r$"),
            "Переместите комплект в папку без разделителей путей, переносов и доллара.")
    info = json.loads(checked(overlay / "overlay.json", OVERLAY))
    files = set(info["files"]) | {"overlay.json"}
    dirs = {str(d) for f in files for d in Path(f).parents}
    for path in overlay.rglob("*"):
        rel = str(path.relative_to(overlay))
        require(not path.is_symlink() and (rel in dirs if path.is_dir() else rel in files),
                f"Посторонний объект в дополнении {rel}")
    for name, digest in info["files"].items():
        checked(overlay / name, digest)
    ui = overlay / "lv2" / BUNDLE
    lib = kit / "lib/ardour9"
    bank = lib / "LV2" / BANK
    index = json.loads((kit / "share/dawlab/lv2.json").read_bytes())
    require(not index["bundles"][BANK]["interfaces"] and not (bank / "gui").exists(),
            "У комплектного EQ10Q уже есть свой редактор.")
    for name, digest in (("eq10qs.so", info["dsp"]), ("eq10qs.ttl", PORTS), ("manifest.ttl", MANIFEST)):
        checked(bank / name, digest)
        require(index["files"][f"lib/lv2/{BANK}/{name}"]["sha256"] == digest,
                f"Несовместимый банк EQ10Q, проверьте {name}.")
    for path in (kit / "start.sh", lib / "ardour-9.8.10", ui / "eq10q-peer"):
        require(path.is_file() and path.resolve() == path and os.access(path, os.X_OK),
                f"Не найден исполняемый файл {path}")
    return lib, ui


def dependencies(path, search=None):
    env = {"LC_ALL": "C"}
    if search:
        env["LD_LIBRARY_PATH"] = search
    proc = sp.run([LOADER, "--list", path], env=env, capture_output=True, timeout=8)
    report = (proc.stdout + proc.stderr).decode(errors="replace")
    require(proc.returncode == 0 and "not found" not in report,
            f"Проверьте системные библиотеки для {path.name}. {report[-400:]}")
    return report


def default_path(report):
    # Lilv exposes no public getter. Accept only one unambiguous compiled-in
    # search list. Never silently replace another build's directories.
    msg = "Не удалось определить пути Lilv. Задайте LV2_PATH явно."
    match = re.search(r"liblilv-0\.so\.\d+ => (/[^\n]+?) \(0x", report)
    require(match, msg)
    entries = Path(match.group(1)).read_bytes().split(b"\0")
    paths = {p for p in entries if re.fullmatch(rb"~/\.lv2(?::/[a-zA-Z0-9_./+\-]+/lv2)+", p)}
    require(len(paths) == 1, msg)
    return paths.pop().decode("ascii")


def search_path(lib, ui):
    require(sys.platform == "linux" and os.uname().machine == "x86_64" and os.access(LOADER, os.X_OK),
            "Нужна Linux x86-64 с загрузчиком glibc.")
    # Worker starts with a clean environment. Host uses start.sh's library path.
    dependencies(ui / "eq10q-peer")
    gui = dependencies(ui / "gui/eq10q_gui.so")
    for name in ("libgtkmm-2.4.so.1", "libgdkmm-2.4.so.1"):
        require(f"{name} => {ui}/gui/private/{name} " in gui, f"Нужна комплектная {name}.")
    host = os.pathsep.join(filter(None, (str(lib), os.getenv("LD_LIBRARY_PATH"))))
    dependencies(ui / "eq10q-external.so", host)
    report = dependencies(lib / "ardour-9.8.10", host)
    original = os.getenv("LV2_PATH")
    if original is None:
        original = default_path(report)
    return str(ui.parent) + (os.pathsep + original if original else "")


def main():
    parser = argparse.ArgumentParser(description="Запустить DAW Lab с отдельным окном EQ10Q Stereo.")
    parser.add_argument("--studio", type=Path, help="папка с доверенным start.sh")
    parser.add_argument("--check", action="store_true", help="проверить без запуска DAW Lab")
    parser.add_argument("args", nargs=argparse.REMAINDER, help="аргументы start.sh после --")
    args = parser.parse_args()
    if args.args and (args.args[0] != "--" or args.check):
        parser.error("Передавайте аргументы Studio после -- и без --check.")
    kit = args.studio.resolve(strict=True) if args.studio else studio(HERE.parent)
    path = search_path(*validate(kit, HERE / "overlay"))
    if args.check:
        print(f"EQ10Q Stereo · файлы и зависимости проверены\n{kit}\nLV2_PATH={path}")
        return
    require(os.getenv("DISPLAY"), "Для внешнего окна нужен дисплей X11 или XWayland.")
    start = str(kit / "start.sh")
    os.execve(start, [start, *args.args[1:]], dict(os.environ, LV2_PATH=path))


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError, TypeError, KeyError, sp.SubprocessError) as error:
        print(f"EQ10Q Stereo · {error}\nДля штатного редактора запустите start.sh из папки DAW Lab.",
              file=sys.stderr)
        sys.exit(2)
