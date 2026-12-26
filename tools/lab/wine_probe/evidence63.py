#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Recheck the six benchmark archives behind preview 63. No DAW, Wine or plugin execution."""
import argparse
from contextlib import redirect_stdout
import hashlib
import io
from pathlib import Path
import re
import sys
import zipfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import current_probe as current
import gui_groups
import compare_writev
import proton_latency
sys.path.insert(0, str(HERE / "priority"))
import live

PINS = {
    "current-abba-01": ("b322f75c10502c217574e785767cea35d9974753d354ed7ca07f392b4de426c4", 10),
    "current-abba-02": ("76fc4624bc7b0541bb2981297a0a4469dd61c0ee0dc4f7d7969c5ea7571c13b0", 10),
    "gui-group-long-1": ("9539d2496f6eb2b05f68bd9791090c5dbafd252ecd84326c20355a6c713cbbc3", 17),
    "gui-rt-active2": ("1566f58bdbfbffdfd8dde9822b9b49e64c5191930bb87b71aede2370d49dd833", 5),
    "proton-latency-abba1": ("1e717c73e810f6b4216b35620c91d8f3171873306976a048cb9b48b52e142b8c", 49),
    "writev-main1": ("54c695bd2c623eb97bbd214d04fb618c3496d996406244f4c23a6c6eddfd97dd", 17),
}
TEXT = """DAW Lab 63 · Как прочитать результаты
17 декабря 2026 года

Архив содержит только измерения, отчёты и их контрольные суммы. Windows-
программы, плагины, сессии, аудиозаписи и профили в него не включены.
Все серии использовали синтетический стереосигнал 48 кГц без оборудования.
Программное опоздание не является измерением аппаратного xrun.

В каждой папке начните с report.json или diagnostic.json. Исходные данные
каждого прогона и сообщения хоста лежат в одноимённых JSON и LOG.
Время указано в наносекундах, память в КиБ. В отчётах finish_ns включает
ожидание пробуждения. processing_ns относится к обработке после пробуждения.
Сравнивайте пары внутри одного набора, учитывайте порядок ABBA.

current-abba-01 и current-abba-02 — четыре Gain64 с одним или четырьмя
процессами. Две независимые серии на комплектном Wine.
gui-group-long-1 — ClickProbe, окна закрыты или открыты, один или четыре хоста.
gui-rt-active2 — отдельный диагностический Winelib, 16 попыток FIFO/5.
proton-latency-abba1 — загрузчик Wine из Proton Experimental и Wine Staging
при 64, 128, 256 кадрах. Проверялся прямой загрузчик, без запуска Steam.
writev-main1 — две частные сборки yabridge, раздельная отправка и пара буферов.
Последний патч в поставку не входит.

Для проверки целостности в распакованном каталоге выполните
sha256sum --strict -c SHA256SUMS

Для повторной проверки данных из корня Git DAW Lab укажите вместо EVIDENCE
путь к распакованному каталогу с этим файлом. Работа полностью автономна.
python3 -IB tools/lab/wine_probe/evidence63.py EVIDENCE

Подробные выводы есть в doc/lab/lanes/rt-gui-61.md, proton-latency-63.md,
rt-proposals-62.md, writev-63.md и sync-12.md.
"""
require = current.require
series = current.series


def digest(data):
    return hashlib.sha256(data).hexdigest()


def priority(folder, data):
    for index, mode in enumerate(("isolated", "shared"), 1):
        row = data["modes"][mode]
        raw = series.verify_run(folder, row, 1, index, mode, 128, 4608, take_snapshot=True)
        require(raw["log_sha256"] == row["log_sha256"], "priority log")
        text = series.read(folder / f"01-{index}-{mode}.log").decode(errors="replace")
        series.match(row, live.measurement(text, mode, 4608))


def verify(root):
    payload = {}
    for name, (pin, count) in PINS.items():
        folder = root / name
        require(not folder.is_symlink() and folder.is_dir(), name)
        files = list(folder.iterdir())
        require(len(files) == count, "unexpected file count " + name)
        for file in files:
            require(file.is_file() and not file.is_symlink() and
                    re.fullmatch(r"[a-z0-9-]+\.(json|log)", file.name), "unexpected entry")
            payload[name + "/" + file.name] = series.read(file)
        diagnostic = name == "gui-rt-active2"
        report = payload[name + ("/diagnostic.json" if diagnostic else "/report.json")]
        require(digest(report) == pin, "unexpected report " + name)
        data = series.decode(report)
        with redirect_stdout(io.StringIO()):
            if diagnostic:
                priority(folder, data)
            elif name.startswith("current-"):
                current.verify(folder)
            elif name == "gui-group-long-1":
                gui_groups.verify(folder)
            elif name == "proton-latency-abba1":
                proton_latency.verify(folder)
            elif name == "writev-main1":
                compare_writev.verify(folder)
        print("PASS", name, count)
    manifest = "".join(f"{digest(blob)}  {name}\n" for name, blob in sorted(payload.items()))
    require(digest(manifest.encode()) == "2fe109c00650c013a9c7bd1d688fb3b58f4c1a177421045c67726075a3178865",
            "changed evidence files")
    return payload


def write(root, output):
    payload = verify(root)
    payload["README.txt"] = TEXT.encode()
    manifest = "".join(f"{digest(blob)}  {name}\n" for name, blob in sorted(payload.items()))
    payload["SHA256SUMS"] = manifest.encode()
    with zipfile.ZipFile(output, "x") as archive:
        for name, body in sorted(payload.items()):
            info = zipfile.ZipInfo("DAW-Lab-63-data/" + name, (2026, 12, 17, 0, 0, 0))
            info.external_attr = 0o100644 << 16
            archive.writestr(info, body, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    with zipfile.ZipFile(output) as archive:
        require(all(archive.read("DAW-Lab-63-data/" + name) == body for name, body in payload.items()),
                "archive round trip")
    print(len(payload), digest(output.read_bytes()), output.name)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("directory", type=Path)
    cli.add_argument("--out", type=Path)
    options = cli.parse_args()
    if options.out:
        write(options.directory, options.out)
    else:
        verify(options.directory)
