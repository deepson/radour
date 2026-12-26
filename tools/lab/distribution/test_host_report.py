# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic series and in-memory runner files. No DAW, Wine or external tools."""
from copy import deepcopy
import gzip
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import stat
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import host_report as hr


def stats(value):
    return {"p50": value // 2, "p95": value, "p99": value, "p999": value, "max": 2 * value}


def fixture():
    runs = []
    for i, (side, ns, kib) in enumerate((("isolated", 200000, 40960), ("shared", 205000, 20480),
                                         ("shared", 300001, 30720), ("isolated", 300000, 40960))):
        hosts = 4 if side == "isolated" else 1
        runs.append(dict(pair=i//2+1, report=1, order=i%2+1, confirmed_mode=side,
                         hosts_min=hosts, hosts_max=hosts, host_count_confirmed=True,
                         pss_samples=500, samples=500, inaccessible_max=0, hosts_pss_peak_kib=kib,
                         finish_ns=stats(ns), processing_ns=stats(100000), deadline_misses=0,
                         scheduler_before={}, scheduler_after={}, reported_realtime={"no": 8}))
    group = dict(block_size=128, cycles=10000, pairs=2, AB=1, BA=1, runs=runs,
                 budget_floor_ns=2666666, build_sha256="b"*64, sample_sufficient=False,
                 limitations={"few_pairs": "", "duration": "", "caller_rt": ""})
    group[hr.DELTA] = {"finish_p999_ns": 2500.5, "processing_p999_ns": 0, hr.PSS: -15360}
    return dict(schema="lab-gain-series-v1", sample_rate=48000, instances=4,
                reported_audio_matches_reference=True, auto_grouping_allowed=False,
                sample_sufficient=False, groups=[group],
                inputs=[dict(block_size=128, cycles=10000, build_sha256="b"*64)])


def runner(data, compressed=False):
    files = {}
    report = dict(executed=True, runs=[], series=[], source_sha256={"observer.py": "c"*64})
    if compressed:
        report["sidecar_compression"] = "gzip"
    for r in data["groups"][0]["runs"]:
        mode = r["confirmed_mode"]
        report["series"].append([r["pair"], r["order"], mode])
        report["runs"].append(r.copy())
        content = json.dumps(dict(block_size=128, cycles=10000, finish=r["finish_ns"],
                                  processing=r["processing_ns"], wake=stats(100000))).encode()
        key = f'{r["pair"]:02d}-{r["order"]}-{mode}.json'
        if compressed:
            content = gzip.compress(content)
            key += ".gz"
        files[key] = content
        r["raw_sha256"] = hashlib.sha256(content).hexdigest()
        r["file"] = "/home/private/ignored"
    files["report.json"] = json.dumps(report).encode()
    data["inputs"][0]["report_sha256"] = hashlib.sha256(files["report.json"]).hexdigest()
    return files


def attach(data, files):
    def read(path):
        return files[str(path)]
    with patch.object(Path, "is_dir", return_value=False), \
            patch.object(Path, "lstat", return_value=SimpleNamespace(st_mode=stat.S_IFREG, st_size=512)), \
            patch.object(Path, "read_bytes", read):
        return hr.attach(data, [Path("report.json")])


class Tags(HTMLParser):
    def __init__(self):
        super().__init__()
        self.stack, self.labels, self.controls = [], [], []

    def handle_starttag(self, tag, attrs):
        if tag in {"a", "script", "iframe", "img", "link", "object", "base", "form"}:
            raise AssertionError(tag)
        for key, _ in attrs:
            if key in ("src", "href") or key.startswith("on"):
                raise AssertionError(key)
        if tag == "input":
            self.controls.append(dict(attrs)["id"])
        if tag == "label":
            self.labels.append(dict(attrs)["for"])
        if tag not in ("meta", "input"):
            self.stack.append(tag)

    def handle_endtag(self, tag):
        if self.stack.pop() != tag:
            raise AssertionError(tag)


class HostReport(unittest.TestCase):
    def setUp(self):
        self.data = fixture()
        self.g = self.data["groups"][0]
        self.r = self.g["runs"][0]

    def test_paired_sign_and_fractional_median(self):
        html = hr.render(self.data)
        for label in ("Пара 1 · AB", "Пара 2 · BA", "+2,5005 мкс", "−15,00 МиБ",
                      "Медиана +37,50 %", "0 из 40 000", "Данных недостаточно",
                      "Автоматическая группировка запрещена"):
            self.assertIn(label, html)
        self.assertNotIn('class="wake_ns"', html)

    def test_generated_structure_and_privacy(self):
        bad = "<script>/home/private/93456</script>"
        self.g["limitations"]["caller_rt"] = bad
        self.r["file"] = bad
        self.r["pid"] = 93456
        html = hr.render(self.data)
        for token in ("private", "93456", "url(", "http:", "https:"):
            self.assertNotIn(token, html)
        parser = Tags()
        parser.feed(html)
        parser.close()
        self.assertEqual(parser.stack, [])
        self.assertEqual(parser.controls, parser.labels)
        self.assertEqual(len(parser.controls), 3)
        self.assertIn("scale:checked", html)
        self.assertIn("default-src 'none'", html)

    def test_runner_and_compressed_inputs(self):
        for compressed in (True, False):
            data = fixture()
            sources = attach(data, runner(data, compressed))
            html = hr.render(data, sources)
            self.assertIn("ccccccc", html)
            self.assertIn('class="wake_ns"', html)
            self.assertNotIn("ignored", html)

    def test_series_omits_runner_pair(self):
        files = runner(self.data)
        self.g["runs"] = self.g["runs"][:2]
        with self.assertRaises(ValueError):
            attach(self.data, files)

    def test_digest_mismatch(self):
        for name in ("01-1-isolated.json", "report.json"):
            data = fixture()
            files = runner(data)
            files[name] += b" "
            with self.assertRaises(ValueError):
                attach(data, files)

    def test_report_and_series_disagree(self):
        files = runner(self.data)
        self.r["pss_samples"] -= 1
        with self.assertRaises(ValueError):
            attach(self.data, files)

    def test_missing_pss_excludes_group(self):
        for changes in (dict(pss_samples=499), dict(inaccessible_max=1),
                        dict(hosts_min=2, host_count_confirmed=False)):
            data = fixture()
            g = data["groups"][0]
            g["runs"][0].update(changes)
            g[hr.DELTA][hr.PSS] = None
            html = hr.render(data)
            self.assertIn("Сравнение памяти исключено", html)
            self.assertNotIn("Оценка экономии", html)

    def test_negative_savings(self):
        self.r[hr.PSS] = 10240
        self.g[hr.DELTA][hr.PSS] = 0
        html = hr.render(self.data)
        self.assertIn("Медиана −37,50 %", html)

    def test_misses_are_not_xruns(self):
        self.r["deadline_misses"] = 1
        self.r["finish_ns"]["max"] = 3200000
        html = hr.render(self.data)
        self.assertIn("120,00 %", html)
        self.assertIn("−0,5 шт.", html)
        self.assertIn("Аппаратные xruns", html)

    def test_missing_processing(self):
        self.r["processing_ns"] = None
        self.g[hr.DELTA]["processing_p999_ns"] = None
        self.assertNotIn('class="processing_ns"', hr.render(self.data))

    def test_inconsistent_numbers(self):
        for change in (dict(pair=2), dict(confirmed_mode="shared"), dict(order=2),
                       dict(samples=True), dict(pss_samples=501), dict(deadline_misses=10001), dict(deadline_misses=1),
                       dict(processing_ns=stats(300000))):
            data = fixture()
            data["groups"][0]["runs"][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                hr.render(data)

    def test_bad_series(self):
        for change in (dict(auto_grouping_allowed=True), dict(reported_audio_matches_reference=False),
                       dict(sample_sufficient=True), dict(schema="unknown")):
            with self.assertRaises(ValueError):
                hr.render({**self.data, **change})
        self.g[hr.DELTA]["finish_p999_ns"] = 2500
        with self.assertRaises(ValueError):
            hr.render(self.data)

    def test_multiple_groups(self):
        entry = deepcopy(self.data["inputs"][0])
        entry["build_sha256"] = "a"*64
        self.data["inputs"].append(entry)
        group = deepcopy(self.g)
        group["build_sha256"] = entry["build_sha256"]
        for row in group["runs"]:
            row["report"] = 2
        self.data["groups"].append(group)
        parser = Tags()
        parser.feed(hr.render(self.data))
        self.assertEqual(len(set(parser.controls)), 6)

    def test_duplicate_keys(self):
        with self.assertRaises(ValueError):
            hr.decode('{"runs":[],"runs":[]}')


if __name__ == "__main__":
    unittest.main()
