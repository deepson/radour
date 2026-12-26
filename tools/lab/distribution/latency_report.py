#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Автономный HTML по метрикам wine_probe. Чтение только указанных файлов."""
import argparse
import json
import re
import sys
from html import escape

MODES = {"native": "Нативный контроль", "isolated": "Отдельные хосты", "shared": "Общий хост"}
PHASES = {"wake": "Пробуждение", "processing": "Обработка", "finish": "Весь цикл"}
RANKS = {"p50": 500, "p95": 950, "p99": 990, "p999": 999, "max": 1000}
UNKNOWN = "нет данных"


def require(ok, message="Некорректный формат данных"):
    if not ok:
        raise ValueError(message)


def number(n, minimum=0):
    require(type(n) is int and minimum <= n < 2**63, "Некорректное числовое поле")
    return n


def unique(items):
    result = dict(items)
    require(len(items) == len(result), "Повтор ключа JSON")
    return result


def read(path):
    with open(path, encoding="utf-8") as stream:
        return json.load(stream, object_pairs_hook=unique)


def conditions(data):
    return tuple(number(data[k], 1) for k in ("sample_rate", "block_size", "instances"))


def probe(mode, data):
    require(number(data["schema"]) == 1)
    require(data["backend"] == ("native-fixture" if mode == "native" else "yabridge"),
            "Тип измерителя не соответствует аргументу")
    require(data["gui"] is False and data["xruns"] is None, "Ожидается стенд без GUI и устройства")
    rate, block, _ = conditions(data)
    budget = block * 10**9
    require(number(data["budget_floor_ns"]) == budget // rate, "Неверный бюджет цикла")
    count = number(data["cycles"], 1) - number(data["dropped"])
    require(count > 0)
    for name in PHASES:
        values = [number(data[name][k]) for k in RANKS]
        require(values == sorted(values), "Нарушен порядок перцентилей")
        if count < 1000:
            require(values[-1] == values[-2], "p99,9 расходится с максимумом короткой серии")
    for key in RANKS:
        require(max(data["wake"][key], data["processing"][key]) <= data["finish"][key],
                "Фаза превышает полный цикл")
    hist = data["finish_ns"]
    require(type(hist) is list)
    previous = seen = late = 0
    for ns, freq in hist:
        require(number(ns, 1) > previous, "Гистограмма не упорядочена")
        previous = ns
        seen += number(freq, 1)
        if ns * rate > budget:
            late += freq
        for key, rank in RANKS.items():
            if (seen - freq) * 1000 < rank * count <= seen * 1000:
                require(data["finish"][key] == ns, "Перцентиль расходится с гистограммой")
    require(seen == count and late == number(data["deadline_misses"]),
            "Гистограмма расходится со счётчиками")
    for key in ("pcm_sha256", "state_sha256", "restored_sha256"):
        require(re.fullmatch("[0-9a-f]{64}", data[key]), "Отсутствует корректный SHA-256")
    return data


def fmt(value, places=0):
    if not places:
        return f"{value:,}".replace(",", " ")
    return f"{value:,.{places}f}".replace(",", " ").replace(".", ",")


def policy(sched):
    name = sched.get("policy")
    if name not in ("OTHER", "FIFO", "RR", "BATCH", "IDLE", "DEADLINE", "EXT"):
        return UNKNOWN
    p = sched.get("priority")
    return name if p is None else f"{name} · {number(p)}"


def memory(kib):
    return fmt(number(kib, 1) / 1024, 2) + " МиБ"


def trace(data):
    if data is None:
        return UNKNOWN
    require(number(data["schema_version"]) == 1)
    s = data["summary"]
    if s is None:
        return "неполная трасса"
    return (f'{memory(s["pss_peak_kib"])} · процессов {number(s["processes_peak"], 1)}'
            f' · срезов {number(s["resource_samples"], 1)}')


def table(head, rows, caption):
    # No paths, runtime labels, log messages or free-form metadata enter the DOM.
    headers = "".join(f'<th scope="col">{escape(h)}</th>' for h in head)
    body = []
    for label, *values in rows:
        cells = "".join(f"<td>{escape(v)}</td>" for v in values)
        body.append(f'<tr><th scope="row">{escape(label)}</th>{cells}</tr>')
    return (f'<div class="scroll"><table><caption>{escape(caption)}</caption>'
            f'<thead><tr>{headers}</tr></thead><tbody>{"".join(body)}</tbody></table></div>')


def card(mode, data, resources):
    rate, block, instances = conditions(data)
    cycles = data["cycles"]
    period = block * 10**9 / rate
    peak = data["finish"]["max"]
    pct = peak * 100 / period
    status = " over" if data["deadline_misses"] else ""
    before = policy(data["scheduler_before"])
    after = policy(data["scheduler_after"])
    restore = "совпало" if data["state_sha256"] == data["restored_sha256"] else "расхождение"
    return f"""<article class="{mode}{status}">
<h3>{MODES[mode]}</h3>
<p>{fmt(rate)} Гц · {block} кадров · {instances} экз.</p>
<p>{fmt(cycles)} циклов · {fmt(cycles * block / rate, 3)} с по плану</p>
<strong>{fmt(pct, 2)} %</strong> бюджета
<div class="track" aria-hidden="true"><div style="width:{min(pct, 100):.3f}%"></div></div>
<p>Максимум {fmt(peak / 1000, 3)} из {fmt(period / 1000, 3)} мкс</p>
<dl><dt>Пропуски срока</dt><dd>{fmt(data['deadline_misses'])}</dd>
<dt>Потеряно записей</dt><dd>{fmt(data['dropped'])}</dd>
<dt>Состояние после восстановления</dt><dd>{restore}</dd>
<dt>Вызвавший поток, до → после</dt><dd>{before} → {after}</dd>
<dt>Пик PSS</dt><dd>{trace(resources)}</dd></dl></article>"""


def measurements(runs, traces):
    same = len({(*conditions(d), d["cycles"]) for d in runs.values()}) == 1
    notes = ["Одиночные прогоны не подтверждают преимущество режима или экономию памяти."]
    if not same:
        notes.append("Условия или длина различаются. Напрямую сравнивать строки нельзя.")
    elif len(runs) > 1:
        for label, key in (("PCM", "pcm_sha256"), ("Состояние", "state_sha256")):
            equal = len({d[key] for d in runs.values()}) == 1
            notes.append(f"{label} между прогонами — " + ("хеши совпали." if equal else "хеши различаются."))
    if any(d["state_sha256"] != d["restored_sha256"] for d in runs.values()):
        notes.append("Есть ошибка восстановления состояния.")
    if any(d["dropped"] for d in runs.values()):
        notes.append("Есть потерянные записи. Пропуски срока посчитаны только по доступным циклам.")
    if any(d["cycles"] - d["dropped"] < 1000 for d in runs.values()):
        notes.append("При числе наблюдений меньше 1 000 p99,9 совпадает с максимумом.")
    cards = "".join(card(m, d, traces.get(m)) for m, d in runs.items())
    timing = []
    for phase, label in PHASES.items():
        rows = [(MODES[m], *(fmt(d[phase][key] / 1000, 3) for key in ("p50", "p99", "p999", "max")))
                for m, d in runs.items()]
        timing.append(table(("Режим", "p50", "p99", "p99,9", "Максимум"), rows, label + " · мкс"))
    return f"""<aside><b>Недостаточно данных для выбора хоста</b><p>{' '.join(notes)}</p></aside>
<section><h2>Худший цикл относительно бюджета</h2>
<div class="cards">{cards}</div>
<p>Бюджет равен размеру блока, делённому на частоту. Полоса заканчивается на 100 %.
Пропуск срока означает выход за пределы периода. Аппаратные xruns и работа GUI не измерялись.</p>
<p>Режимы yabridge указаны при создании отчёта. Класс DSP-потока Wine по политике вызывающего потока определить нельзя.
PSS учитывает общие страницы памяти пропорционально их использованию процессами.
Показан пик для набора процессов из приложенной трассы, если она есть.</p></section>
<section><h2>Где проходит время</h2>
<p>Пробуждение — от планового начала до входа в обработку. Обработка включает вызов цепочки,
а для yabridge ещё и ожидание ответа моста. Весь цикл измерен от планового начала до возврата.
p50 — медиана. Уровень p99 покрывает 99 % наблюдений, p99,9 — 99,9 %.
Перцентили разных фаз не складываются.</p>
{''.join(timing)}</section>"""


def check_section(data):
    require(number(data["schema_version"]) == 1 and data["scope"] == "linux_self_and_system")
    sched = data["scheduler"]

    def limit(key):
        value = sched[key]["soft"]
        if value is None:
            return UNKNOWN
        if value == "unlimited":
            return "без лимита"
        return str(number(value)) if key == "rtprio" else fmt(number(value) / 2**20, 2) + " МиБ"

    rt = data["kernel"]["realtime"]
    require(rt is None or type(rt) is bool)
    rows = [("Поток диагностики", policy(sched)), ("Лимит RT-приоритета", limit("rtprio")),
            ("Лимит блокировки памяти", limit("memlock_bytes")),
            ("Признак realtime ядра", {None: UNKNOWN, True: "да", False: "нет"}[rt])]
    return ("<section><h2>Окружение проверки</h2>" +
            table(("Параметр", "Значение"), rows, "rt_check · мягкие лимиты") +
            "<p>Отдельный снимок процесса диагностики. Назначение RT для моста не проверялось.</p></section>")


def compare_section(data):
    require(number(data["schema_version"]) == 1 and data["source"] in ("synthetic", "measured"))
    synthetic = data["source"] == "synthetic"
    title = "Синтетика · только демонстрация" if synthetic else "Измерения по данным rt_compare"
    groups = data["groups"]
    require(type(groups) is list and groups)
    rows = []
    pairs = 0
    for i, group in enumerate(groups, 1):
        rate, block, n = conditions(group["conditions"])
        gui = group["conditions"]["gui"]
        require(gui in ("open", "closed"))
        state = "открыт" if gui == "open" else "закрыт"
        count = number(group["pairs"], 1)
        pairs += count
        for side in ("A", "B"):
            w, t = group["worst"][side], group["totals"][side]
            rows.append((f"№{i} · {side} · {rate} Гц / {block} · {n} экз. · GUI {state}",
                         fmt(count), fmt(number(t["cycles"], 1)), fmt(number(t["deadline_misses"])),
                         fmt(number(w["p999_ns"], 1) / 1000, 3), memory(w["pss_peak_kib"]),
                         fmt(number(w["processes_peak"], 1))))
    require(pairs == number(data["pairs"]) and type(data["issues"]) is list)
    header = ("Группа и вариант", "Пар", "Циклы", "Пропуски", "p99,9 · мкс", "PSS", "Процессы")
    return (f"<section><h2>Отдельная серия A/B</h2><p>{title}. Пар {pairs}. "
            f"Замечаний в сводке {len(data['issues'])}. "
            "Метки A и B относятся только к этой серии. В таблице приведены худшие p99,9 "
            "и пики ресурсов. Эти значения не переносятся на прогоны выше.</p>" +
            table(header, rows, "rt_compare · по группам условий") + "</section>")


STYLE = """
*{box-sizing:border-box}body{margin:0;background:#f4f6fa;color:#192838;font:16px/1.5 system-ui,sans-serif}
main{max-width:1160px;margin:auto;padding:clamp(14px,4vw,48px)}
header{border-top:5px solid #185665;padding-top:14px}small{color:#185665;font-weight:700;letter-spacing:.1em}
h1,h2,h3{line-height:1.2;margin:.5em 0}h1{font-size:clamp(28px,5vw,46px);letter-spacing:-.03em}
h2{font-size:24px}p{margin:.5em 0;color:#41546a}section{margin-top:32px}
aside{margin-top:20px;padding:15px 20px;background:#fff2d6;border-left:5px solid #ae5900}
aside b{color:#743900}aside p{color:#613b11;margin-bottom:0}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(290px,100%),1fr));gap:14px;margin:17px 0}
article,.scroll{background:white;border:1px solid #d5dee6;border-radius:12px}
article{padding:18px;--accent:#205875;border-top:4px solid var(--accent)}
.isolated{--accent:#5c4c96}.shared{--accent:#006e66}.over{--accent:#ac301a}
article strong{color:var(--accent);font-size:29px;font-variant-numeric:tabular-nums}
.track{background:#e8edf2;border-radius:6px;overflow:hidden}.track div{height:10px;background:var(--accent)}
dl{margin-bottom:0;border-top:1px solid #ddd}dt{font-size:14px;color:#41546a;margin-top:8px}dd{margin:0;font-weight:600}
.scroll{overflow:auto;margin-top:16px}table{width:100%;border-collapse:collapse;font-variant-numeric:tabular-nums}
caption{font-size:18px;font-weight:bold;text-align:left;padding:12px}
td,th{padding:9px 12px;border-top:1px solid #e1e6ee;text-align:right;white-space:nowrap}
th:first-child{text-align:left;white-space:normal;width:30%}thead{background:#eef3f8;color:#354b60}
@media print{body{background:white;font-size:10pt}main{padding:0}.scroll{overflow:visible}
article,.scroll,aside{break-inside:avoid}h2{break-after:avoid}.cards{grid-template-columns:repeat(3,1fr)}
td,th,article{padding:5px}table{font-size:9pt}}
"""


def render(inputs, check=None, compare=None, traces=None):
    require(inputs and set(inputs) <= MODES.keys(), "Укажите хотя бы один запуск")
    traces = traces or {}
    require(set(traces) <= inputs.keys(), "Трасса без соответствующего запуска")
    runs = {m: probe(m, inputs[m]) for m in MODES if m in inputs}
    body = measurements(runs, traces)
    if check is not None:
        body += check_section(check)
    if compare is not None:
        body += compare_section(compare)
    return f"""<!doctype html>
<html lang="ru"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>DAW Lab · Время аудиоцикла</title><style>{STYLE}</style></head>
<body><main><header><small>DAW LAB / ПРОВЕРКА МОСТА</small>
<h1>Время аудиоцикла</h1><p>Стенд Gain · программное измерение без аудиоустройства</p></header>
{body}</main></body></html>
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for mode, title in MODES.items():
        parser.add_argument("--" + mode, metavar="JSON", help=title)
    parser.add_argument("--check", "--rt-check", metavar="JSON", help="снимок rt_check")
    parser.add_argument("--compare", "--rt-compare", metavar="JSON", help="отчёт rt_compare --json")
    parser.add_argument("--trace", nargs=2, action="append", metavar=("РЕЖИМ", "JSON"),
                        help="rt_trace для native, isolated или shared")
    parser.add_argument("-o", "--output", "--out", metavar="HTML", help="новый файл, по умолчанию stdout")
    args = parser.parse_args()
    try:
        inputs = {m: read(getattr(args, m)) for m in MODES if getattr(args, m)}
        traces = {}
        for mode, path in args.trace or []:
            require(mode in inputs and mode not in traces, "Неизвестный или повторный режим трассы")
            traces[mode] = read(path)
        doc = render(inputs, read(args.check) if args.check else None,
                     read(args.compare) if args.compare else None, traces)
        if args.output and args.output != "-":
            with open(args.output, "x", encoding="utf-8") as stream:
                stream.write(doc)
        else:
            sys.stdout.write(doc)
    except FileExistsError:
        parser.error("Файл отчёта уже существует")
    except (OSError, ValueError, TypeError, KeyError, AttributeError, RecursionError):
        parser.error("Проверьте доступность файлов, форматы и согласованность метрик")


if __name__ == "__main__":
    main()
