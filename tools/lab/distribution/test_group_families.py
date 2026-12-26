# SPDX-License-Identifier: GPL-3.0-or-later
"""Only offline Lab Gain records and temporary synthetic files. Pass --box for field acceptance."""
import argparse
from contextlib import redirect_stdout, redirect_stderr
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
BASE = "e8ab1fa2e89b13817421f87578a1e9dfede6d0d0"
BOX = None


def setUpModule():
    global gate, fake
    dist = HERE
    if not (dist / "rt_compare.py").is_file():
        temp = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(temp.cleanup)
        dist = Path(temp.name) / "distribution"
        dist.mkdir()
        (dist.parent / "wine_probe").mkdir()
        for file in ("wine_probe/series.py", "wine_probe/sched_report.py", "wine_probe/test_series.py",
                     "wine_probe/test_sched_report.py", "distribution/rt_compare.py"):
            (dist.parent / file).write_bytes(subprocess.check_output(
                ["git", "show", f"{BASE}:tools/lab/{file}"], cwd=HERE))
        for name in ("group_readiness.py", "group_families.py"):
            shutil.copyfile(HERE / name, dist / name)
        saved = {k: sys.modules.pop(k) for k in ("group_families", "group_readiness") if k in sys.modules}

        def restore():
            for key in ("group_families", "group_readiness"):
                sys.modules.pop(key, None)
            sys.modules.update(saved)

        unittest.addModuleCleanup(restore)
    sys.path.insert(0, str(dist))
    unittest.addModuleCleanup(sys.path.remove, str(dist))
    import group_families as gate
    fake = gate.ready.sibling("../wine_probe/test_sched_report.py")


def only(items):
    result, = items
    return result


class Synthetic(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.off, self.on = self.base / "off", self.base / "on"
        fake.pair(self.off, False, 10)
        fake.pair(self.on, True, 20)

    def test_matched_controls_never_supply_missing_pss(self):
        result = gate.assess([self.on, self.off])
        group = only(result["families"])
        self.assertEqual(group["decision"], "blocked")
        off, on = group["conditions"]
        self.assertIsNone(group["checks"]["pss_coverage"])
        self.assertIsNone(off["checks"]["pss_coverage"])
        self.assertTrue(on["checks"]["pss_coverage"])
        self.assertIn("incomplete_pss", off["failures"])
        self.assertNotIn("hosts_pss_peak_kib", only(off["pairs"])["delta"])
        self.assertTrue(all(c["on_minus_off"] is not None for c in group["controls"]))
        self.assertIn("no_gui_series", group["failures"])
        self.assertIn("xruns_unknown", group["failures"])
        self.assertIn("duration", group["failures"])
        self.assertIn("low_headroom", group["failures"])
        self.assertIsNone(on["checks"]["dsp_rt"])

    def test_pair_numbers_scoped_to_input_not_mixed_across_conditions(self):
        other = self.base / "other"
        fake.pair(other, True, 30, order="BA")
        group = only(gate.assess([self.on, self.off, other])["families"])
        off, on = group["conditions"]
        self.assertEqual((off["headless_pairs"], on["headless_pairs"]), (1, 2))
        self.assertEqual([(p["input"], p["pair"], p["order"]) for p in on["pairs"]],
                         [(1, 1, "AB"), (3, 1, "BA")])
        self.assertTrue(all(c["on_minus_off"] is None for c in group["controls"]))
        self.assertFalse(on["checks"]["balanced_pairs"])

    def test_different_build_or_block_never_pools(self):
        other = self.base / "other"
        fake.fixture.make_report(other, block=64, seed=30)
        path = self.on / "report.json"
        saved = json.loads(path.read_bytes())
        saved["source_sha256"]["observer.py"] = "9" * 64
        fake.fixture.save(path, saved)
        result = gate.assess([self.on, other, self.off])
        self.assertEqual(len(result["families"]), 3)
        for group in result["families"]:
            self.assertEqual(only(group["conditions"])["headless_pairs"], 1)
            self.assertIn("unmatched_pss_control", group["failures"])

    def test_unknown_policy_is_not_zero_rt_and_disallows_control(self):
        other = self.base / "unknown"

        def change(snapshot):
            snapshot["hosts"]["groups"] = [fake.policy("EXT", 8)]

        fake.pair(other, False, 30, modify=change)
        group = only(gate.assess([self.on, other])["families"])
        hosts = only(group["conditions"][0]["pairs"])["scheduler"]["A"]["hosts"]
        self.assertIsNone(hosts["rt_process_range"])
        self.assertIsNone(group["conditions"][0]["checks"]["all_hosts_rt"])
        self.assertEqual(hosts["unknown_threads"], 8)
        self.assertTrue(all(c["excluded"] for c in group["controls"]))

    def test_incomplete_snapshot_excludes_all_pss_contrasts(self):
        partial = self.base / "partial"
        fake.pair(partial, False, 50, modify=lambda s: s["hosts"].update(missed=1))
        group = only(gate.assess([self.on, partial])["families"])
        self.assertFalse(group["conditions"][0]["checks"]["snapshot_complete"])
        self.assertIsNone(group["conditions"][0]["checks"]["all_hosts_rt"])
        self.assertTrue(all(c["on_minus_off"] is None for c in group["controls"]))

    def test_dropped_records_fail_closed_before_comparison(self):
        file = self.off / "01-2-shared.json"
        raw = json.loads(file.read_bytes())
        raw["dropped"] = 1
        fake.fixture.save(file, raw)
        err, out = io.StringIO(), io.StringIO()
        with redirect_stderr(err), redirect_stdout(out), self.assertRaises(SystemExit) as exc:
            gate.main([str(self.on), str(self.off), "--json"])
        self.assertEqual(exc.exception.code, 2)
        self.assertIn("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО", err.getvalue())
        self.assertIn("dropped", err.getvalue())
        self.assertEqual(out.getvalue(), "")

    def test_missing_phase_is_unknown(self):
        for file in self.on.glob("0*.json"):
            raw = json.loads(file.read_bytes())
            del raw["processing"], raw["wake"]
            fake.fixture.save(file, raw)
        group = only(gate.assess([self.on])["families"])
        item = only(group["conditions"])
        for field in ("processing_tail", "wake_tail", "processing_within_period"):
            self.assertIsNone(item["checks"][field])
        self.assertIn("missing_processing_p999_ns", item["failures"])

    def test_one_missing_phase_cannot_supply_a_control_for_the_other_mode(self):
        path = self.on / "01-2-shared.json"
        raw = json.loads(path.read_bytes())
        del raw["processing"]
        fake.fixture.save(path, raw)
        group = only(gate.assess([self.off, self.on])["families"])
        self.assertIn("missing_processing_p999_ns", group["failures"])
        self.assertTrue(all(c["excluded"] and c["on_minus_off"] is None for c in group["controls"]))

    def test_invalid_archive_duplicate_and_unknown_input(self):
        paths = [self.on, self.off]
        saved = fake.report.analyze(paths)
        archive = self.base / "scheduler.json"
        fake.fixture.save(archive, saved)
        # Match by SHA-256, never by position in the user's argument list.
        self.assertTrue(gate.assess(paths[::-1], scheduler_files=[archive])["archives"])
        with self.assertRaises(ValueError):
            gate.assess([self.on], scheduler_files=[archive])
        with self.assertRaises(ValueError):
            gate.assess([self.off, self.off])
        saved["groups"][0]["runs"][0]["roles"]["hosts"]["rt_threads"] += 1
        fake.fixture.save(archive, saved)
        with self.assertRaisesRegex(ValueError, "sched-report"):
            gate.assess(paths, scheduler_files=[archive])

    def test_tampering_with_pss_or_deadlines_refused(self):
        summary = self.on / "report.json"
        original = summary.read_bytes()
        for key in ("deadline_misses", "pss_samples", "hosts_pss_peak_kib"):
            changed = json.loads(original)
            changed["runs"][0][key] += 1
            fake.fixture.save(summary, changed)
            with self.subTest(key=key), self.assertRaises(ValueError):
                gate.assess([self.on, self.off])
        summary.write_bytes(original)
        (self.on / "01-1-isolated.log").unlink()
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as exc:
            gate.main([str(self.on), str(self.off)])
        self.assertEqual(exc.exception.code, 2)

    def test_five_pairs_still_cannot_replace_duration_and_gui(self):
        paths = [self.on]
        for i in range(1, 5):
            folder = self.base / f"extra-{i}"
            fake.pair(folder, True, 30 + 2 * i, order="BA" if i % 2 else "AB")
            paths.append(folder)
        group = only(gate.assess(paths)["families"])
        item = only(group["conditions"])
        self.assertTrue(item["checks"]["balanced_pairs"])
        self.assertNotIn("few_pairs", group["failures"])
        self.assertFalse(item["checks"]["duration"])
        self.assertEqual(group["eligible_pairs"], dict(open=0, closed=0))
        self.assertEqual(group["decision"], "blocked")


class ControlledTrials(unittest.TestCase):
    def setUp(self):
        if BOX is None:
            self.skipTest("supply --box with live-controlled-2,3,4 and saved analyses")
        self.paths = [BOX / f"live-controlled-{i}" for i in (2, 3, 4)]
        self.archive = BOX / "series-34/series.json"
        self.scheduler = BOX / "scheduler-report/sched-report.json"

    def test_recorded_series_and_scheduler(self):
        result = gate.assess(self.paths, [self.archive], [self.scheduler])
        self.assertEqual(result["decision"], "blocked")
        self.assertFalse(result["auto_grouping_allowed"])
        self.assertEqual([x["sha256"] for x in result["archives"]], [
            "5ed189789a6c069489ee14dd859b934bc2f0ddf2b710d6af0c3f6efe29e653c6",
            "7e113d40110677d661e06df46c44fce45f0099f45cfd70ee1a81becfee143e7a"])
        self.assertEqual(result["reports"], [
            "e744f3db4e9b93d7ed3e3dc7976f6d9dda5e4cb00fe55547449eb5db25cdbc5e",
            "3330564cfb9b5bd1880ef87c33be188be1ce77b12b588295cfd945b89cb91356",
            "76ecda758953ba08a8fda1e8b1d576af6da28baef681927506762d798203a27f"])
        self.assertEqual(len(result["families"]), 2)
        by_input = {}
        for family in result["families"]:
            self.assertEqual(family["decision"], "blocked")
            self.assertTrue({"few_pairs", "duration", "no_gui_series", "worse_p999_ns",
                             "caller_rt", "bridge_rt", "dsp_role_unknown"} <= set(family["failures"]))
            for item in family["conditions"]:
                self.assertEqual((item["AB"], item["BA"], item["minimum_cycles"]), (1, 1, 112500))
                self.assertFalse(item["checks"]["finish_tail"])
                self.assertFalse(item["checks"]["gui_complete"])
                self.assertEqual(item["headless_pairs"], 2)
                by_input[only({p["input"] for p in item["pairs"]})] = item
        self.assertEqual(sorted(by_input), [1, 2, 3])
        old, off, on = (by_input[i] for i in (1, 2, 3))
        self.assertEqual([c["misses"] for c in (old, off, on)],
                         [dict(A=0, B=0), dict(A=3, B=1), dict(A=2, B=0)])
        self.assertTrue(old["checks"]["deadlines"])
        self.assertFalse(on["checks"]["deadlines"])
        self.assertFalse(off["checks"]["deadlines"])
        self.assertIsNone(old["pairs"][0]["scheduler"]["A"]["hosts"])
        self.assertIsNone(old["checks"]["snapshot_complete"])
        self.assertIsNone(old["checks"]["all_hosts_rt"])
        for c in (off, on):
            self.assertTrue(c["checks"]["snapshot_complete"])
            self.assertFalse(c["checks"]["all_hosts_rt"])
            self.assertIsNone(c["checks"]["dsp_rt"])
        self.assertIsNone(off["checks"]["pss_coverage"])
        self.assertIsNone(off["pairs"][0]["B"]["hosts_pss_peak_kib"])
        self.assertEqual(on["pairs"][0]["scheduler"]["B"]["hosts"]["rt_process_range"], [0, 0])
        self.assertEqual(on["pairs"][1]["scheduler"]["A"]["loader"]["threads"], 14)
        self.assertEqual(off["pairs"][1]["scheduler"]["A"]["loader"]["threads"], 13)
        self.assertIn("processing_overrun_A", off["pairs"][1]["issues"])
        self.assertIn("processing_overrun_A", on["pairs"][0]["issues"])
        self.assertIn("worse_processing_p999_ns", on["pairs"][1]["issues"])
        self.assertEqual([[p["delta"]["p999_ns"] for p in c["pairs"]] for c in (old, off, on)],
                         [[163851, 43082], [436633, -379214], [-96591, 245098]])
        paired = only(f for f in result["families"] if len(f["conditions"]) == 2)
        self.assertFalse(paired["checks"]["deadlines"])
        self.assertFalse(paired["checks"]["finish_tail"])
        self.assertFalse(paired["checks"]["duration"])
        self.assertFalse(paired["checks"]["gui_complete"])
        self.assertFalse(paired["checks"]["pss_controls_matched"])
        a, b = paired["controls"]
        self.assertEqual(a["mode"], "isolated")
        self.assertTrue(a["excluded"])
        self.assertIsNone(a["on_minus_off"])
        self.assertEqual(b["mode"], "shared")
        self.assertEqual(b["on_minus_off"]["finish_p999_ns"], -103148)
        self.assertEqual(b["on_minus_off"]["processing_p999_ns"], 202019.5)

    def test_reordered_inputs_legacy_archive_and_cli(self):
        argv = [str(p) for p in reversed(self.paths)] + [
            "--series", str(self.archive), "--scheduler", str(self.scheduler)]
        legacy = BOX / "series-02/series.json"
        if legacy.is_file():
            argv += ["--series", str(legacy)]
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(gate.main(argv), 1)
        for fragment in ("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО", "Пропуски срока A/B 3/1", "+245.098",
                         "Максимум обработки", "Пригодных пар open/closed нет"):
            self.assertIn(fragment, out.getvalue())
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(gate.main(argv + ["--json"]), 1)
        self.assertEqual(len(json.loads(out.getvalue())["archives"]), 2 + int(legacy.is_file()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--box", type=Path)
    args, rest = parser.parse_known_args()
    BOX = args.box
    unittest.main(argv=[sys.argv[0], *rest])
