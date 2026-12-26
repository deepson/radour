# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic offline checks for the HTML report and its CLI."""
import contextlib
from html.parser import HTMLParser
import io
import json
import unittest
from unittest.mock import patch

import latency_report as report
import rt_compare


def sample(native=False):
    scheduler = {"policy": "OTHER", "priority": 0}
    return dict(schema=1, backend="native-fixture" if native else "yabridge",
                sample_rate=48000, block_size=128, instances=4, cycles=128,
                budget_floor_ns=2666666, xruns=None, gui=False, dropped=0, deadline_misses=0,
                scheduler_before=scheduler, scheduler_after=scheduler,
                wake=dict.fromkeys(report.RANKS, 40000),
                processing=dict(p50=20000, p95=20000, p99=30000, p999=40000, max=40000),
                finish=dict(p50=60000, p95=60000, p99=70000, p999=80000, max=80000),
                finish_ns=[[60000, 126], [70000, 1], [80000, 1]],
                state_sha256="b"*64, restored_sha256="b"*64, pcm_sha256="a"*64)


class Structure(HTMLParser):
    def __init__(self):
        super().__init__()
        self.stack = []
        self.tags = []

    def handle_starttag(self, tag, attrs):
        if tag in {"script", "iframe", "a", "img", "link", "object", "form", "base"}:
            raise AssertionError(tag)
        for key, _ in attrs:
            if key.startswith("on") or key in ("src", "href"):
                raise AssertionError(key)
        self.tags.append(tag)
        if tag != "meta":
            self.stack.append(tag)

    def handle_endtag(self, tag):
        if self.stack.pop() != tag:
            raise AssertionError(tag)


class Report(unittest.TestCase):
    def test_complete_comparison(self):
        html = report.render({"shared": sample(), "native": sample(True), "isolated": sample()})
        parser = Structure()
        parser.feed(html)
        parser.close()
        self.assertEqual(parser.stack, [])
        self.assertEqual(parser.tags.count("article"), 3)
        self.assertEqual(parser.tags.count("table"), 3)
        self.assertIn("default-src 'none'", html)
        self.assertNotIn("url(", html)
        for text in ("Недостаточно данных", "3,00 %", "p99,9 совпадает", "Пробуждение",
                     "Обработка", "Весь цикл", "хеши совпали", "Аппаратные xruns",
                     "70,000", "80,000", "0,341 с", "OTHER · 0"):
            self.assertIn(text, html)
        self.assertEqual(html.count("Пик PSS</dt><dd>нет данных"), 3)

    def test_finish_is_not_a_sum_of_quantiles(self):
        d = sample()
        d["wake"].update(p99=41000, p999=42000, max=42000)
        html = report.render({"shared": d})
        self.assertIn("80,000", html)
        self.assertNotIn("82,000", html)

    def test_corrupt_phase(self):
        d = sample()
        d["wake"].update(max=90000, p999=90000)
        with self.assertRaises(ValueError):
            report.render({"shared": d})

    def test_short_series_and_misses(self):
        d = sample()
        d["finish"].update(max=3200000, p999=3200000)
        d["processing"].update(max=3160000, p999=3160000)
        d["finish_ns"][-1][0] = 3200000
        d["deadline_misses"] = 1
        html = report.render({"isolated": d})
        self.assertIn("120,00 %", html)
        self.assertIn("width:100.000%", html)
        self.assertIn("Пропуски срока</dt><dd>1", html)

    def test_lost_samples(self):
        d = sample()
        d.update(cycles=129, dropped=1)
        self.assertIn("потерянные записи", report.render({"isolated": d}))

    def test_incompatible_conditions(self):
        d = sample()
        d["instances"] = 3
        html = report.render({"native": sample(True), "shared": d})
        self.assertIn("сравнивать строки нельзя", html)
        self.assertNotIn("хеши совпали", html)

    def test_identity_failures(self):
        d = sample()
        d.update(pcm_sha256="f"*64, state_sha256="e"*64)
        html = report.render({"shared": d, "isolated": sample()})
        self.assertIn("ошибка восстановления", html)
        self.assertEqual(html.count("хеши различаются"), 2)
        self.assertNotIn(d["pcm_sha256"], html)

    def test_fail_closed(self):
        for key, value in (("schema", True), ("backend", "native-fixture"), ("xruns", 0),
                           ("gui", True), ("budget_floor_ns", 2666667), ("deadline_misses", 1),
                           ("cycles", 129), ("sample_rate", 0), ("block_size", float("inf")),
                           ("instances", False), ("finish_ns", [[60000, 128]]),
                           ("finish_ns", [[60000, 126], [80000, 1], [70000, 1]])):
            with self.subTest(key=key), self.assertRaises(ValueError):
                report.render({"shared": {**sample(), key: value}})
        with self.assertRaises(ValueError):
            report.render({})

    def test_check_privacy_and_trace(self):
        bad = "</dd><script>/home/private/inputs 846837</script>"
        d = sample()
        d["scheduler_before"].update(policy=bad, pid=846837)
        d["path"] = bad
        check = {"schema_version": 1, "scope": "linux_self_and_system",
                 "scheduler": dict(policy="FIFO", priority=75, rtprio={"soft": 85},
                                   memlock_bytes={"soft": "unlimited"}),
                 "kernel": {"realtime": None}, "warnings": [{"message": bad}]}
        trace = {"schema_version": 1, "workers": {bad: {"pid": 846837}},
                 "summary": dict(pss_peak_kib=8192, processes_peak=4, resource_samples=6)}
        html = report.render({"shared": d}, check, traces={"shared": trace})
        self.assertIn("FIFO · 75", html)
        self.assertIn("без лимита", html)
        self.assertIn("8,00 МиБ · процессов 4 · срезов 6", html)
        for token in ("<script", "846837", "/home", "private"):
            self.assertNotIn(token, html)

    def test_missing_trace(self):
        traces = {"shared": {"schema_version": 1, "summary": None}}
        self.assertIn("неполная трасса", report.render({"shared": sample()}, traces=traces))
        with self.assertRaises(ValueError):
            report.render({"isolated": sample()}, traces=traces)

    def test_distinct_summary(self):
        result = rt_compare.compare(rt_compare.example())
        result["profiles"]["A"]["runtime"] = "/home/private"
        result["issues"] = ["<script>"]
        html = report.render({"native": sample(True)}, compare=result)
        self.assertIn("Синтетика", html)
        self.assertIn("Пар 10", html)
        self.assertIn("390,62 МиБ", html)
        self.assertNotIn("/home", html)
        self.assertNotIn("<script>", html)
        self.assertIn("Пик PSS</dt><dd>нет данных", html)

    def test_cli_and_duplicate_keys(self):
        out = io.StringIO()
        with patch("sys.argv", ["report", "--shared", "input"]), contextlib.redirect_stdout(out):
            with patch("builtins.open", return_value=io.StringIO(json.dumps(sample()))):
                report.main()
            with patch("builtins.open", return_value=io.StringIO('{"a":1,"a":2}')), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as exc:
                report.main()
        self.assertEqual(exc.exception.code, 2)
        self.assertTrue(out.getvalue().startswith("<!doctype html>"))

    def test_output_is_exclusive(self):
        with patch("sys.argv", ["report", "--native", "i", "-o", "o"]), \
                patch.object(report, "read", return_value=sample(True)), \
                patch("builtins.open", side_effect=FileExistsError) as opened, \
                contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            report.main()
        opened.assert_called_once_with("o", "x", encoding="utf-8")


if __name__ == "__main__":
    unittest.main()
