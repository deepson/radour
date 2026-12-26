# SPDX-License-Identifier: GPL-3.0-or-later
"""Run with python3 -B tools/lab/perf/test_pending_phases.py. No build or audio engine."""
from contextlib import redirect_stdout
import csv
import io
import sys
import unittest
from unittest.mock import patch

if __package__:
    from . import pending_phases as phases
else:
    import pending_phases as phases

PARTS = ("sources_us", "regions_us", "routes_us", "playlists_us")


def load(name="pending_state.csv"):
    with (phases.HERE / name).open(newline="") as fp:
        return list(csv.DictReader(fp))


class Reports(unittest.TestCase):
    def test_archived_reports(self):
        for name, sizes, trials in (
            ("pending_phases.csv", (1000, 10000), 16),
            ("pending_state.csv", (1000, 10000), 8),
            ("pending_timepos.csv", (1000, 10000), 8),
            ("pending_fades.csv", (1000, 10000), 8),
            ("pending_sources.csv", (1000,), 8),
            ("pending_independent.csv", (1000,), 8),
        ):
            with self.subTest(name=name):
                out = io.StringIO()
                args = ["pending_phases.py", "--report", str(phases.HERE / name)]
                with patch.object(sys, "argv", args), redirect_stdout(out), \
                        patch.object(phases.experiment, "build", side_effect=AssertionError("unexpected build")):
                    phases.main()
                lines = out.getvalue().splitlines()
                historical = name == "pending_phases.csv"
                columns = "p50 / p95 / max (ms)" if historical else "p50 / max (ms)"
                headers = [f"{n} {mode} n = {trials} {columns}" for n in sizes for mode in ("dom", "stream")]
                self.assertEqual([line for line in lines if " n = " in line], headers)
                rows = load(name)
                for index, header in enumerate(headers):
                    count, mode = header.split()[:2]
                    cases = [r for r in rows if r["initial"] == count and r["mode"] == mode and int(r["trial"])]
                    self.assertEqual(len(cases), trials)
                    begin = lines.index(header) + 1
                    end = lines.index(headers[index + 1]) if index + 1 < len(headers) else len(lines)
                    metrics = {line.split()[0]: line.split()[1:] for line in lines[begin:end]}
                    self.assertEqual("other_us" in metrics, not historical)
                    keys = ("build_us", "save_us", "total_us")
                    if not historical:
                        keys += PARTS + ("other_us",)
                        for row in cases:
                            row["other_us"] = int(row["build_us"]) - sum(int(row[k]) for k in PARTS)
                    for key in keys:
                        values = sorted(int(r[key]) for r in cases)
                        # Nearest rank. For 16 samples p95 is the maximum.
                        ranks = (8, 16, 16) if historical else (4, 8)
                        expected = [f"{values[i - 1] / 1000:.3f}" for i in ranks]
                        self.assertEqual(metrics[key], expected, (header, key))

    def test_optimizations_keep_capture_and_xml_sizes(self):
        baseline = load()
        for filename in ("pending_timepos.csv", "pending_fades.csv"):
            optimized = load(filename)
            self.assertEqual(len(baseline), len(optimized))
            for left, right in zip(baseline, optimized):
                for key in ("mode", "series", "initial", "trial", "regions_before", "frames", "xml_bytes"):
                    self.assertEqual(left[key], right[key], (filename, key, left, right))

    def test_incomplete_or_reordered_capture(self):
        rows = load("pending_sources.csv")
        for bad in ([], rows[1:], rows[:-1], rows[:2] + rows[3:], rows[:1] + rows,
                    [r for r in rows if r["series"] != "1"], [r for r in rows if r["trial"] == "0"]):
            with self.subTest(length=len(bad)), self.assertRaises(ValueError):
                phases.check_series(bad)
        for key, value in (("pending_calls", "1"), ("mode", "stream"), ("regions_before", "999")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                phases.check_series([dict(rows[0], **{key: value})] + rows[1:])

    def test_nested_timings(self):
        rows = load()
        row = rows[0]
        # A warm-up must be validated even though it is excluded from quantiles.
        for field in PARTS:
            for value in (None, "", "1.5", "-1", row["build_us"]):
                with self.subTest(field=field, value=value), self.assertRaises((ValueError, RuntimeError)):
                    phases.summarize([dict(row, **{field: value})] + rows[1:])
            with self.subTest(missing=field), self.assertRaises((ValueError, RuntimeError)):
                phases.summarize([{k: v for k, v in r.items() if k != field} for r in rows])
        with self.assertRaises((ValueError, RuntimeError)):
            phases.summarize(rows[:-1] + [dict(rows[-1], playlists_us="0")])

    def test_uniform_schema(self):
        rows = load()
        plain = [{k: v for k, v in r.items() if k not in PARTS} for r in rows]
        phases.check_series(plain)
        for mixed in (plain[:1] + rows[1:], rows[:1] + plain[1:], rows[:-1] + [dict(rows[-1], other_us="1")]):
            with self.assertRaises(ValueError):
                phases.check_series(mixed)
        # A summary computes the residual without adding it to the input schema.
        with redirect_stdout(io.StringIO()):
            phases.summarize(rows)
        self.assertEqual(rows, load())

    def test_exact_boundaries(self):
        rows = load()
        row = rows[0]
        nested = sum(int(row[k]) for k in phases.parts)
        self.assertEqual(phases.check_parts(dict(row, build_us=nested)), 0)
        self.assertEqual(phases.check_parts(dict(row, build_us=nested + 1)), 1)
        with self.assertRaises((RuntimeError, ValueError)):
            phases.check_parts(dict(row, build_us=nested - 1))
        measured = sum(int(row[k]) for k in ("build_us", "write_us", "rename_us", "destroy_us"))
        phases.check_series([dict(row, save_us=measured)] + rows[1:])
        for bad in (dict(row, save_us=measured - 1), dict(row, total_us=int(row["save_us"]) - 1),
                    dict(row, rename_us="-1")):
            with self.assertRaises(ValueError):
                phases.check_series([bad] + rows[1:])


class ProbeSource(unittest.TestCase):
    def test_generated_cpp(self):
        for generate in (phases.timed_source, phases.state_source, phases.source_probe):
            with self.subTest(generate=generate.__name__):
                source = generate()
                self.assertEqual(source.count("Session::save_state ("), 1)
                # Automatic objects die in reverse declaration order.
                self.assertLess(source.index("Stamp after"), source.index("XMLTree tree;"))
                self.assertLess(source.index("XMLTree tree;"), source.index("Stamp before"))
                self.assertLess(source.index("start_state ="), source.index("before_write ="))
                self.assertLess(source.index("before_write ="), source.index("start_rename ="))
                self.assertEqual(source.count('"final.xml"'), int(generate is phases.source_probe))
                nested = generate is not phases.timed_source
                self.assertEqual(source.count("Session::state ("), int(nested))
                if nested:
                    self.assertIn("state_calls != calls_before + 1", source)
                    stamps = ("src_start", "src_end", "reg_start", "reg_end",
                              "routes_start", "lists_start", "lists_end")
                    positions = [source.index(f"const auto {stamp} =") for stamp in stamps]
                    self.assertEqual(positions, sorted(positions))
                    call = source.index("_playlists->add_state (")
                    self.assertLess(positions[-2], call)
                    self.assertLess(call, positions[-1])


if __name__ == "__main__":
    unittest.main()
