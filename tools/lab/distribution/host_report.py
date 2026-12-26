#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Автономные графики по результатам wine_probe/series.py. Эксперименты не запускаются."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import stat
from statistics import median
import sys
import zlib

RATE = 48000
MODES = {"isolated": "A", "shared": "B"}
PHASES = {"finish_ns": "Весь цикл", "processing_ns": "Обработка", "wake_ns": "Пробуждение"}
PSS = "hosts_pss_peak_kib"
DELTA = "median_paired_delta_shared_minus_isolated"


def check(ok, message="Несогласованные данные серии"):
    if not ok:
        raise ValueError(message)


def integer(n, low=0, high=2**63-1):
    check(type(n) is int and low <= n <= high)
    return n


def fingerprint(value):
    check(type(value) is str and re.fullmatch("[a-f0-9]{64}", value))
    return value


def unique(items):
    result = dict(items)
    check(len(result) == len(items), "Повтор ключа JSON")
    return result


def decode(raw):
    return json.loads(raw, object_pairs_hook=unique)


def read(path, digest=None):
    info = path.lstat()
    check(stat.S_ISREG(info.st_mode) and info.st_size <= 4 * 1024**2,
          "Нужен обычный файл до 4 МиБ")
    payload = path.read_bytes()
    if digest is not None:
        check(hashlib.sha256(payload).hexdigest() == fingerprint(digest),
              "Отпечаток файла runner отличается от серии")
    if path.suffix == ".gz":
        with gzip.GzipFile(fileobj=io.BytesIO(payload)) as stream:
            payload = stream.read(16 * 1024**2 + 1)
        check(len(payload) <= 16 * 1024**2)
    return decode(payload)


def attach(data, paths):
    """Optionally bind each input to its runner report and digest-checked raw timings."""
    check(len(paths) == len(data["inputs"]), "Нужен runner для каждого входа в исходном порядке")
    sources = {}
    pending = set()
    for idx, (path, entry) in enumerate(zip(paths, data["inputs"]), 1):
        path = path / "report.json" if path.is_dir() else path
        obj = read(path, entry["report_sha256"])
        check(obj["executed"] is True)
        check(len(obj["runs"]) == len(obj["series"]))
        pending.update((idx, slot) for slot in range(len(obj["runs"])))
        sources[idx] = path.parent, obj
    for g in data["groups"]:
        for r in g["runs"]:
            folder, obj = sources[integer(r["report"], 1)]
            pair, slot = integer(r["pair"], 1, 5), integer(r["order"], 1, 2)
            mode = r["confirmed_mode"]
            check(mode in MODES)
            pos = (pair - 1) * 2 + slot - 1
            pending.remove((r["report"], pos))
            check(obj["series"][pos] == [pair, slot, mode])
            summary = obj["runs"][pos]
            for k in ("pair", "order", "confirmed_mode", "samples", "pss_samples", PSS,
                      "hosts_min", "hosts_max", "host_count_confirmed", "inaccessible_max",
                      "deadline_misses", "scheduler_before", "scheduler_after", "reported_realtime"):
                check(summary[k] == r[k])
            # Never resolve an arbitrary filename from the series.
            suffix = ".gz" if obj.get("sidecar_compression") == "gzip" else ""
            raw = read(folder / f"{pair:02d}-{slot}-{mode}.json{suffix}", r["raw_sha256"])
            check(raw["finish"] == r["finish_ns"] and raw.get("processing") == r["processing_ns"])
            check(raw["cycles"] == g["cycles"] and raw["block_size"] == g["block_size"])
            r["wake_ns"] = raw.get("wake")
    check(not pending, "В сводке пропущены запуски runner")
    return [fingerprint(obj["source_sha256"]["observer.py"])[:7] for _, obj in sources.values()]


def complete_pss(r):
    # Same eligibility rule as wine_probe/series.py. A missing sample is not zero.
    return (r["host_count_confirmed"] is True and r["inaccessible_max"] == 0
            and r["pss_samples"] == r["samples"])


def validate_run(r, cycles, block):
    mode = r["confirmed_mode"]
    check(mode in MODES)
    late = integer(r["deadline_misses"], 0, cycles)
    check((late > 0) == (integer(r["finish_ns"]["max"]) * RATE > block * 10**9))
    samples = integer(r["samples"])
    n = integer(r["pss_samples"], 0, samples)
    if samples:
        integer(r["inaccessible_max"])
        integer(r["hosts_max"], integer(r["hosts_min"]))
    target = 4 if mode == "isolated" else 1
    check(r["host_count_confirmed"] is (samples > 0 and r["hosts_min"] == r["hosts_max"] == target))
    if n:
        integer(r[PSS], 1)
    else:
        check(r[PSS] is None)
    for phase in PHASES:
        values = r.get(phase)
        if values is None:
            check(phase != "finish_ns")
            continue
        prev = 0
        for key in ("p50", "p99", "p999", "max"):
            prev = integer(values[key], prev, integer(r["finish_ns"][key]))
        if cycles < 1000:
            check(values["p999"] == values["max"])


def diff(pairs, metric):
    return median(metric(b) - metric(a) for _, a, b in pairs)


def analyze(g, inputs, seen):
    block, cycles = integer(g["block_size"]), integer(g["cycles"], 128)
    check(block in (64, 128, 256) and g["budget_floor_ns"] == block * 10**9 // RATE)
    runs = g["runs"]
    check(len(runs) == 2 * integer(g["pairs"], 1))
    pairs = []
    for i in range(0, len(runs), 2):
        first, second = runs[i:i+2]
        key = integer(first["report"], 1, len(inputs)), integer(first["pair"], 1, 5)
        check(key not in seen and key == (second["report"], second["pair"]), "Нарушена парность")
        seen.add(key)
        entry = inputs[key[0]-1]
        check((entry["block_size"], entry["cycles"], entry["build_sha256"]) ==
              (block, cycles, g["build_sha256"]))
        check(integer(first["order"]) == 1 and integer(second["order"]) == 2)
        for row in (first, second):
            validate_run(row, cycles, block)
        order = MODES[first["confirmed_mode"]] + MODES[second["confirmed_mode"]]
        check(order in ("AB", "BA"))
        a, b = (first, second) if order == "AB" else (second, first)
        pairs.append((order, a, b))
    ab = sum(order == "AB" for order, _, _ in pairs)
    check(integer(g["AB"]) == ab and integer(g["BA"]) == len(pairs) - ab)
    phases = [k for k in PHASES if all(r.get(k) is not None for r in runs)]
    pss = all(complete_pss(r) for r in runs)
    expected = {"finish_p999_ns": diff(pairs, lambda r: r["finish_ns"]["p999"]),
                "processing_p999_ns": diff(pairs, lambda r: r["processing_ns"]["p999"])
                if "processing_ns" in phases else None,
                PSS: diff(pairs, lambda r: r[PSS]) if pss else None}
    check(expected == g[DELTA], "Медианы парных разностей расходятся с series.py")
    enough = (len(pairs) >= 5 and abs(2*ab - len(pairs)) <= 1 and cycles >= 10000
              and cycles * block >= 300 * RATE and pss
              and all(r["pss_samples"] * RATE >= 10 * cycles * block for r in runs))
    check(g["sample_sufficient"] is enough)
    return pairs, phases, pss, expected


def fmt(value, places=0, signed=False):
    sign = "−" if value < 0 else "+" if signed and value > 0 else ""
    return sign + f"{abs(value):,.{places}f}".replace(",", " ").replace(".", ",")


def unit(n, scale, places, signed=False):
    # An even number of pairs can yield a half-nanosecond median.
    if scale in (1, 1000) and n % 1:
        places += 1
    return fmt(n / scale, places, signed)


def chart(title, pairs, metric, suffix, scale=1000, places=3, budget=None):
    rows = [(label, metric(a), metric(b)) for label, a, b in pairs]
    top = max(max(a, b) for _, a, b in rows) or 1
    body = []
    for index, (order, a, b) in enumerate(rows, 1):
        delta = unit(b-a, scale, places, True)
        body.append(f'<div class="pair"><b>Пара {index} · {order}</b><span>B − A &nbsp; {delta}</span></div>')
        for side, n in (("A", a), ("B", b)):
            marker = f'--local:{n * 100 / top:.4f}%;'
            extra = ""
            if budget:
                pct = n * 100 / budget
                marker += f'--budget:{min(pct, 100):.4f}%;'
                extra = f'<span class="share">{fmt(pct, 2)} %</span>'
            body.append(f'<div class="bar {side}"><b>{side}</b><div class="rail" aria-hidden="true">'
                        f'<div style="{marker}"></div></div>'
                        f'<span>{unit(n, scale, places)}{extra}</span></div>')
    middle = unit(diff(pairs, metric), scale, places, True)
    return (f'<article><h4>{title} · {suffix}</h4>{"".join(body)}'
            f'<footer>Медиана B − A <b>{middle} {suffix}</b></footer></article>')


def timing(index, pairs, phases, budget):
    # Native radio controls work offline, including keyboard navigation.
    buttons, panels = [], []
    for i, phase in enumerate(phases):
        token = f"g{index}-{phase}"
        buttons.append(f'<input type="radio" name="phase{index}" id="{token}" class="{phase}"'
                       f'{" checked" if not i else ""}><label for="{token}">{PHASES[phase]}</label>')
        cards = "".join(chart(title, pairs, lambda r: r[phase][key], "мкс", budget=budget)
                        for title, key in (("p50", "p50"), ("p99,9", "p999")))
        panels.append(f'<div class="panel {phase}"><h3>{PHASES[phase]}</h3>{cards}</div>')
    return (f'<fieldset><legend>Время по фазам</legend>{"".join(buttons)}'
            f'<input type="checkbox" class="scale" id="scale{index}">'
            f'<label for="scale{index}">Шкала по бюджету блока</label>{"".join(panels)}</fieldset>')


def resources(pairs, pss):
    memory = '<article><h4>Пик PSS</h4>Неполные наблюдения. Сравнение памяти исключено.</article>'
    note = ""
    if pss:
        memory = chart("Пик PSS хостов", pairs, lambda r: r[PSS], "МиБ", 1024, 2)
        ratios = [100 * (a[PSS]-b[PSS]) / a[PSS] for _, a, b in pairs]
        values = " · ".join(f"{i} ({label}) {fmt(ratio, 2, True)} %"
                            for i, ((label, _, _), ratio) in enumerate(zip(pairs, ratios), 1))
        note = (f'<p><b>Оценка экономии PSS</b> по парам — {values}. '
                f'Медиана {fmt(median(ratios), 2, True)} %. Расчёт (A − B) / A. '
                'Положительное значение означает меньший пик у B, отрицательное — больший.</p>')
    misses = chart("Пропуски срока", pairs, lambda r: r["deadline_misses"], "шт.", 1, 0)
    return f'<h3>Память и сроки</h3><div class="grid">{memory}{misses}</div>{note}'


def evidence(g):
    rows = []
    for i, r in enumerate(g["runs"]):
        maximum = r["finish_ns"]["max"]
        pct = maximum * RATE * 100 / (g["block_size"] * 10**9)
        host = str(r["hosts_min"]) if r["host_count_confirmed"] else "?"
        pss = fmt(r[PSS]) if complete_pss(r) else "—"
        rows.append(f'<tr><th scope="row">{i//2+1} · {r["order"]} · {MODES[r["confirmed_mode"]]}</th>'
                    f'<td>{fmt(maximum/1000, 3)}</td><td>{fmt(pct, 2)} %</td><td>{host}</td>'
                    f'<td>{pss}</td><td>{r["pss_samples"]} / {r["samples"]}</td></tr>')
    return f"""<details><summary>Все прогоны в порядке запуска</summary>
<div class="scroll"><table><thead><tr><th>Пара · ход · режим</th><th>Максимум, мкс</th>
<th>От бюджета</th><th>Хосты</th><th>Пик PSS, КиБ</th><th>PSS / опросы</th></tr></thead>
<tbody>{''.join(rows)}</tbody></table></div></details>"""


def group_html(index, g, inputs, seen):
    pairs, phases, pss, delta = analyze(g, inputs, seen)
    block, cycles = g["block_size"], g["cycles"]
    duration = fmt(block * cycles / RATE, 3)
    status = ("Формальные пороги объёма достигнуты. Ограничения стенда сохраняются."
              if g["sample_sufficient"] else "Данных недостаточно для выбора режима.")
    notes = []
    if not g["sample_sufficient"]:
        notes.append("Ориентиры — минимум пять сбалансированных пар, 10 000 блоков и 300 с на прогон, "
                     "полный учёт хостов и минимум десять отсчётов PSS в секунду.")
    if "caller_rt" in g["limitations"]:
        notes.append("Нет подтверждения RT вызывающего потока на всех границах измерений.")
    if "bridge_rt" in g["limitations"]:
        notes.append("yabridge подтвердил realtime не для всех загрузок.")
    if "scheduler" in g["limitations"]:
        notes.append("Параметры планировщика менялись.")
    if "sparse_pss" in g["limitations"]:
        notes.append("По крайней мере в одном прогоне получено менее десяти отсчётов PSS в секунду.")
    if "processing_ns" not in phases:
        notes.append("Для обработки не хватает сводок.")
    if "wake_ns" not in phases:
        notes.append("Для графика пробуждения нужны исходные метрики runner.")
    finish = unit(delta["finish_p999_ns"], 1000, 3, True) + " мкс"
    memory = "—" if not pss else unit(delta[PSS], 1024, 2, True) + " МиБ"
    late = sum(r["deadline_misses"] for r in g["runs"])
    return f"""<section>
<h2>Серия {index} · {block} кадров</h2>
<p>Прогонов — {len(pairs)*2}, циклов в каждом — {fmt(cycles)} · {duration} с на прогон ·
бюджет {fmt(block * 10**6 / RATE, 3)} мкс · пар AB {g['AB']}, BA {g['BA']}</p>
<aside><b>{status}</b> {' '.join(notes)}</aside>
<div class="stats"><div>p99,9 цикла · B − A<strong>{finish}</strong></div>
<div>Пик PSS · B − A<strong>{memory}</strong></div>
<div>Пропусков срока всего<strong>{fmt(late)} из {fmt(cycles*len(pairs)*2)}</strong></div></div>
<p>Разницы в сводке — медианы по парам. Число блоков после ранга p99,9 в каждом прогоне — {cycles//1000}.</p>
{timing(index, pairs, phases, block * 10**9 / RATE)}
{resources(pairs, pss)}
{evidence(g)}</section>"""


STYLE = """
*{box-sizing:border-box}body{margin:0;background:#f1f5f7;color:#152f43;font:16px/1.5 system-ui,sans-serif;
font-variant-numeric:tabular-nums}main{max-width:1120px;padding:clamp(14px,4vw,48px);margin:auto}
header{border-top:5px solid #156859;padding-top:14px}small{color:#156859;font-weight:700;letter-spacing:.13em}
h1,h2,h3,h4{line-height:1.2;margin:.55em 0}h1{font-size:clamp(28px,5vw,46px);letter-spacing:-.03em}
h2{font-size:26px}h3,legend{font-size:21px;font-weight:700}h4{font-size:18px;margin-top:0}
section{margin-top:30px;border-top:1px solid #baccd5}p{color:#39546b;margin:.7em 0}
aside{padding:14px 18px;background:#fff2d6;color:#633b11;border-left:4px solid #ad5800}
.A{--ink:#345bb5}.B{--ink:#007566}.bar b,.key{color:var(--ink)}.key{font-weight:750;margin-right:20px;display:inline-block}
.stats,.grid,.panel{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,290px),1fr));gap:14px;margin:16px 0}
article,details,.stats>div{background:white;border:1px solid #d5e0e5;border-radius:14px;padding:18px;min-width:0}
.stats strong{display:block;font-size:clamp(21px,2.4vw,27px);letter-spacing:-.02em}
.pair,footer{display:flex;justify-content:space-between;gap:6px;flex-wrap:wrap;font-size:14px;margin:14px 0 6px}
footer{padding-top:12px;border-top:1px solid #c9d7de}.bar{display:grid;grid-template-columns:1em 1fr minmax(9ch,auto);
align-items:center;gap:8px;margin:.25em 0;text-align:right}.rail{background:#e8eef1;border-radius:4px;overflow:hidden}
.rail div{height:13px;background:var(--ink);width:var(--local)}
.share{display:none}.scale:checked~.panel .share{display:block;color:#39546b;font-size:14px}
.scale:checked~.panel .rail div{width:var(--budget)}label[for^="scale"]{border-style:dashed}fieldset{border:0;min-width:0;padding:0;margin:20px 0}
legend{margin-bottom:10px;padding:0}input{position:absolute;opacity:0;width:1px;height:1px}
label{display:inline-block;cursor:pointer;padding:7px 12px;border-radius:8px;margin:0 6px 6px 0;border:1px solid #9db5c2}
input:checked+label{background:#153449;color:white;border-color:#153449}input:focus-visible+label{outline:3px solid #cd6200}
.panel{display:none;grid-template-columns:repeat(2,minmax(0,1fr))}@media(max-width:720px){.panel{grid-template-columns:1fr}}.panel h3{grid-column:1/-1;margin:0;font-size:16px}
input.finish_ns:checked~.finish_ns.panel,input.wake_ns:checked~.wake_ns.panel,
input.processing_ns:checked~.processing_ns.panel{display:grid}
summary{font-weight:700;cursor:pointer}.scroll{overflow:auto}table{width:100%;border-collapse:collapse;font-size:14px}
th,td{text-align:right;white-space:nowrap;padding:9px;border-bottom:1px solid #d9e3ea}th:first-child{text-align:left}
@media print{body{background:white;font-size:10pt}main{padding:0}label,input{display:none}
.panel{display:grid;grid-template-columns:1fr 1fr}.grid{grid-template-columns:1fr 1fr}
article,aside,.stats{break-inside:avoid}.rail div{print-color-adjust:exact}th,td{font-size:9pt;padding:3px}}
"""


def render(data, observers=()):
    check(data["schema"] == "lab-gain-series-v1" and data["auto_grouping_allowed"] is False
          and data["reported_audio_matches_reference"] is True)
    check(integer(data["sample_rate"]) == RATE and integer(data["instances"]) == 4)
    check(data["groups"] and data["inputs"])
    check(len({(g['block_size'], g['cycles'], g['build_sha256']) for g in data['groups']}) == len(data['groups']))
    seen = set()
    body = "".join(group_html(i, g, data["inputs"], seen) for i, g in enumerate(data["groups"], 1))
    check(data["sample_sufficient"] is all(g["sample_sufficient"] for g in data["groups"]))
    check({n for n, _ in seen} == set(range(1, len(data["inputs"])+1)))
    source = ""
    if observers:
        check(all(re.fullmatch("[a-f0-9]{7}", value) for value in observers))
        source = "<p>Наблюдатель · начало SHA-256 — " + ", ".join(observers) + ".</p>"
    return f"""<!doctype html>
<html lang="ru"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>DAW Lab · Сравнение хостов</title><style>{STYLE}</style></head>
<body><main><header><small>DAW LAB / WINE + YABRIDGE</small><h1>Отдельные хосты или общая группа</h1>
<p>Четыре экземпляра Lab Gain · VST2 x64 · 48 кГц</p>
<span class="key A">A · отдельные хосты</span><span class="key B">B · общий хост</span>
<p>AB и BA показывают порядок запуска. На графиках A всегда сверху. Разница B − A выше нуля
означает рост показателя у B. По умолчанию шкала каждой диаграммы идёт от нуля до её наибольшего значения. На шкале бюджета полоса ограничена 100 %.</p>
<b>Автоматическая группировка запрещена. Отчёт не меняет настройки.</b></header>
{body}
<section><h2>Как читать измерения</h2>
<p>Пробуждение — от планового начала до вызова обработки. Обработка включает ожидание ответа моста.
Весь цикл — от планового начала до возврата. p50 — медиана. p99,9 покрывает 99,9 % циклов.
Перцентили разных фаз не складываются.</p>
<p>Пропуск срока означает, что цикл занял больше одного периода. Аппаратные xruns, графический
интерфейс и реальная сессия DAW здесь не проверялись. Политика вызывающего потока не показывает
режим потоков DSP внутри Wine.</p>
<p>PSS учитывает общие страницы памяти пропорционально. Измерены только хосты yabridge.
Опрос может пропускать пики и влиять на нагрузку. Разности пиков не гарантируют экономию во всей DAW.</p>
<p>По сводке серии контрольные суммы PCM и восстановленного состояния совпали с эталоном.
Согласованность файлов не удостоверяет происхождение эксперимента.</p>{source}
</section></main></body></html>
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("series", type=Path, help="series.json или - для stdin")
    parser.add_argument("--runner", type=Path, action="append", help="каталог runner или его report.json")
    parser.add_argument("-o", "--output", "--out", type=Path, help="новый HTML, по умолчанию stdout")
    args = parser.parse_args()
    try:
        data = decode(sys.stdin.buffer.read()) if str(args.series) == "-" else read(args.series)
        observers = attach(data, args.runner) if args.runner else ()
        html = render(data, observers)
        if args.output and str(args.output) != "-":
            with args.output.open("x", encoding="utf-8") as stream:
                stream.write(html)
        else:
            sys.stdout.write(html)
    except FileExistsError:
        parser.error("Файл отчёта уже существует")
    except (OSError, EOFError, ValueError, KeyError, TypeError, IndexError, AttributeError,
            RecursionError, zlib.error):
        parser.error("Проверьте форматы, соответствие серии файлам runner и парность запусков")


if __name__ == "__main__":
    main()
