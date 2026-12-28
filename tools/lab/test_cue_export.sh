#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
ulimit -c 0
cd "$(dirname "$0")/../.."
probe="$(mktemp -d)"
trap 'rm -rf -- "$probe"' EXIT
rust="${1:-rust-daw/target/release/libdaw_cues.a}"
read -r -a glib <<< "$(pkg-config --cflags --libs glib-2.0)"
"${CXX:-c++}" -std=c++17 -O1 -Wall -Wextra -Werror -Ilibs/ardour tools/lab/test_cue_export.cc \
    "${glib[@]}" "$rust" -ldl -lpthread -lm -o "$probe/check"
env -i HOME="$probe" LC_ALL=C.UTF-8 G_DEBUG=fatal-warnings "$probe/check" "$probe"
python3 -IB - "$probe" <<'PY'
import csv
from pathlib import Path
import sys
root = Path(sys.argv[1]) / "results"
with (root / "лист.csv").open(encoding="utf-8-sig", newline="") as stream:
    header, a, b, c = csv.reader(stream, strict=True)
assert header == ["№", "№ в проекте", "Курсор", "Начало", "Конец", "Роль", "Реплика"]
assert a == ["1", "2", "00:00:00.000", "00:00:00.000", "00:00:00.650", "' =1+1",
             'Привет, "Ян"!\nЕщё\n\n& <b>текст</b>\n00:00:00,000 --> 00:00:10,000']
assert b[-1] == "'=1+2" and c[-2:] == ["Роль\t1", "'-2 + 3"] and c[2] == "00:00:00.050"
with (root / "series.csv").open(encoding="utf-8-sig", newline="") as stream:
    rows = csv.reader(stream, strict=True)
    assert next(rows) == header
    for i, row in enumerate(rows, 1):
        assert len(row) == 7 and row[:2] == [str(i), str(i * 2)]
        assert row[-2:] == ["Голос", f"Текст {2*i-1}"]
    assert i == 50000 and row[3:5] == ["02:46:40.150", "02:46:40.200"]
print("PASS independent CSV parse, Unicode, formula guards and all 50000 matches")
PY
