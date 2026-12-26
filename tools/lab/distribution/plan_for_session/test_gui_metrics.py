# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline ClickProbe controls and a full session-admission regression. No measurement code runs."""
import argparse
from contextlib import redirect_stdout, redirect_stderr
from copy import deepcopy
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
BASE = "89995335426f05ab5e57416d82dfba1c853b2198"
ARCHIVE = None
SHOW = False


def prepare(root):
    # The standalone lane has no GUI reader and predates the fixed groups.py.
    dist = root / "distribution"
    for item in ("distribution/groups.py", "distribution/rt_compare.py", "wine_probe/gui_groups.py",
                 "wine_probe/gui_group.h", "wine_probe/current_probe.py", "wine_probe/studio_runtime.py",
                 "wine_probe/series.py", "wine_probe/runner.py", "ui_win_probe/private_click.py"):
        (root / item).parent.mkdir(exist_ok=True)
        (root / item).write_bytes(subprocess.check_output(
            ["git", "show", f"{BASE}:tools/lab/{item}"], cwd=HERE))
    for name in ("group_strategy", "test_group_strategy", "group_families", "group_readiness", "host_evidence"):
        shutil.copyfile(HERE.parent / (name + ".py"), dist / (name + ".py"))
    folder = dist / HERE.name
    shutil.copytree(HERE / "demo", folder / "demo")
    for name in ("gui_metrics", "plan", "test_plan", "session_graph"):
        shutil.copyfile(HERE / (name + ".py"), folder / (name + ".py"))
    return folder


def setUpModule():
    global gui, project
    folder = HERE
    if not (HERE.parents[1] / "wine_probe/gui_groups.py").is_file():
        temp = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(temp.cleanup)
        folder = prepare(Path(temp.name))
    names = ("gui_metrics", "gui_groups", "current_probe", "series", "studio_runtime",
             "private_click", "test_plan", "test_group_strategy", "plan_for_session",
             "plan_for_session.plan", "session_graph")
    paths = sys.path.copy()
    cached = {key: sys.modules.pop(key) for key in names if key in sys.modules}

    def restore():
        sys.path[:] = paths
        for key in names:
            sys.modules.pop(key, None)
        sys.modules.update(cached)

    unittest.addModuleCleanup(restore)
    sys.path.insert(0, str(folder))
    import gui_metrics as gui
    import test_plan as project
    project.setUpModule()


class Pair(unittest.TestCase):
    def setUp(self):
        timing = dict(p50=20, p95=30, p99=40, p999=50, max=60)
        self.a = dict(hosts_pss_peak_kib=100, hosts_rss_peak_kib=200, caller_cpu_ns=2000,
                      hosts_max=4, deadline_misses=0, outliers=0,
                      **{k: timing.copy() for k in gui.PHASES})
        self.b = dict(deepcopy(self.a), hosts_max=1, hosts_pss_peak_kib=90)

    def test_exact_threshold_not_a_permission(self):
        result = gui.screen(self.a, self.b, 48000, 128)
        self.assertTrue(result["observed_checks_passed"])
        self.assertNotIn("decision", result)
        self.b["hosts_pss_peak_kib"] = 91
        self.assertFalse(gui.screen(self.a, self.b, 48000, 128)["memory_gain"])

    def test_one_ns_veto_for_every_phase(self):
        for phase in gui.PHASES:
            with self.subTest(phase=phase), patch.dict(self.b[phase], p999=51):
                result = gui.screen(self.a, self.b, 48000, 128)
                self.assertTrue(result["memory_gain"])
                self.assertEqual(result["p999_regressions"], [phase])
                self.assertFalse(result["observed_checks_passed"])
                self.assertEqual(result["issues"], ["worse_" + phase + "_p999"])

    def test_deadline_and_reserve_on_either_side(self):
        for side, run in (("A", self.a), ("B", self.b)):
            with patch.dict(run, deadline_misses=1), patch.dict(run["finish_ns"], p999=2400001, max=2700000):
                issues = gui.screen(self.a, self.b, 48000, 128)["issues"]
                self.assertIn(side + "_deadline", issues)
                self.assertIn(side + "_low_headroom", issues)

    def test_integer_timings_only(self):
        for bad in (False, None, 50.0, -1):
            with patch.dict(self.b["wake_ns"], p999=bad), self.assertRaises(ValueError):
                gui.screen(self.a, self.b, 48000, 128)


class Project(unittest.TestCase):
    def test_full_session_memory_gain_cannot_rescue_one_ns(self):
        data = project.receipts()

        def verdict():
            return project.plan.decide(project.PROJECT, project.PIN, data, transport="stopped")

        self.assertEqual(verdict()["decision"], "recommend")
        profile = data["snapshots"]["dub.ardour"]
        evidence, = profile["bundle"]["evidence"].values()
        a, b = evidence["trials"]["runs"][:2]
        # Raise only p99.9 above A. Rebuild the comparator output, resources and all safety bindings.
        b["finish_ns"][-2][0] = a["finish_ns"][-2][0] + 1
        project.helper.refresh(profile)
        report = evidence["report"]
        self.assertTrue(report["consistent_resource_gain"])
        self.assertEqual(report["issues"], ["worse_p999_ns"])
        self.assertEqual(verdict()["decision"], "blocked")
        self.assertFalse(verdict()["recommended_paths"])


class Field(unittest.TestCase):
    def setUp(self):
        if ARCHIVE is None:
            self.skipTest("Передайте --archive gui-group-long-1 для полевой сверки")
        self.enterContext(patch.object(subprocess, "Popen", side_effect=AssertionError("только чтение")))

    def clone(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        return shutil.copytree(ARCHIVE, tmp / "copy", symlinks=True)

    def test_measured_pairs_and_veto_even_when_median_improves(self):
        result = gui.assess(ARCHIVE)
        self.assertEqual(result["decision"], "blocked")
        self.assertEqual(result["measured_verdict"], "reject")
        self.assertFalse(result["project_evidence"] or result["auto_grouping_allowed"] or result["public_use_allowed"])
        self.assertEqual((result["module_count"], result["instances"]), (1, 4))
        self.assertTrue({"few_pairs", "duration", "A_deadline", "A_processing_overrun", "p999_veto",
                         "bridge_rt", "caller_rt"} <= set(result["measurement_failures"]))
        closed, opened = (result["conditions"][key] for key in ("closed", "open"))
        for group in (closed, opened):
            self.assertEqual((group["AB"], group["BA"], group["minimum_cycles"]), (1, 1, 112500))
            self.assertEqual(group["failed_pairs"], 2)
            self.assertTrue(group["all_pairs_save_memory"] and group["p999_regressed"])
        self.assertEqual(opened["median_delta"]["finish_p999_ns"], -52879)
        pairs = closed["pairs"] + opened["pairs"]
        self.assertEqual([p["order"] for p in pairs], ["AB", "BA", "BA", "AB"])
        self.assertEqual([p["delta"]["finish_ns"]["p999"] for p in pairs], [45534, 99984, 24457, -130215])
        self.assertEqual([p["delta"]["processing_ns"]["p999"] for p in pairs], [260809, -95158, 146053, -136506])
        self.assertEqual([p["delta"]["wake_ns"]["p999"] for p in pairs], [-221610, 206888, 47366, -63426])
        self.assertEqual([p["delta"]["hosts_pss_peak_kib"] for p in pairs], [-30211, -27813, -34403, -16116])
        self.assertEqual([p["A"]["deadline_misses"] for p in pairs], [2, 0, 0, 0])
        self.assertEqual(pairs[-1]["issues"], ["worse_processing_ns_max"])
        for pair in pairs:
            self.assertFalse(pair["observed_checks_passed"])
            for side in ("A", "B"):
                self.assertIsNone(pair[side]["xruns"])
        with self.assertRaises(ValueError):
            project.plan.decide(project.PROJECT, project.PIN, result, transport="stopped")

    def test_cli_and_archive_identity(self):
        text = io.StringIO()
        with redirect_stdout(text):
            self.assertEqual(gui.main([str(ARCHIVE)]), 1)
        if SHOW:
            print(text.getvalue())
        for part in ("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО", "+24.457", "-130.215", "245.019", "-52.879", "2/5", "2/0", "ClickProbe.dll"):
            self.assertIn(part, text.getvalue())
        raw = io.StringIO()
        with redirect_stdout(raw):
            self.assertEqual(gui.main([str(ARCHIVE), "--json"]), 1)
        self.assertEqual(json.loads(raw.getvalue())["report_sha256"], gui.LONG_1)
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as exc:
            gui.main([str(ARCHIVE), "--report-sha256", "0"*64])
        self.assertEqual(exc.exception.code, 2)

    def test_missing_and_linked_data(self):
        folder = self.clone()
        path = folder / "04-open-isolated.json"
        path.unlink()
        with self.assertRaises(OSError):
            gui.assess(folder)
        path.symlink_to(ARCHIVE / path.name)
        with self.assertRaises(ValueError):
            gui.assess(folder)

    def test_repin_does_not_replace_recomputation(self):
        folder = self.clone()
        file = folder / "report.json"
        original = json.loads(file.read_bytes())
        for field, value in (("host_sha256", "0"*64), ("version", "changed"), ("cycles", 512),
                             ("auto_grouping_allowed", True), ("runs", list(reversed(original["runs"])))):
            with self.subTest(field=field):
                raw = json.dumps(dict(original, **{field: value})).encode()
                file.write_bytes(raw)
                with self.assertRaises(ValueError):
                    gui.assess(folder, gui.sha(raw))

    def test_changed_histogram_even_with_updated_digests(self):
        folder = self.clone()
        path = folder / "03-open-shared.json"
        row = json.loads(path.read_bytes())
        row["finish"]["p999"] -= 1
        path.write_text(json.dumps(row))
        file = folder / "report.json"
        report = json.loads(file.read_bytes())
        report["runs"][2].update(raw_sha256=gui.sha(path.read_bytes()), finish_ns=row["finish"])
        file.write_text(json.dumps(report))
        with self.assertRaises(ValueError):
            gui.assess(folder, gui.sha(file.read_bytes()))

    def test_editor_and_memory_logs(self):
        folder = self.clone()
        path = folder / "03-open-shared.log"
        original = path.read_bytes()
        file = folder / "report.json"
        report = json.loads(file.read_bytes())
        for bad in (original.replace(b"visible=4", b"visible=3"), original + b"\nLAB_CLICK_GROUP invalid\n",
                    original.replace(b'"pss_kib"', b'"missing"'),
                    original.replace(b'"pss_kib":21109', b'"pss_kib":false', 1)):
            self.assertNotEqual(bad, original)
            path.write_bytes(bad)
            report["runs"][2]["log_sha256"] = gui.sha(bad)
            file.write_text(json.dumps(report))
            with self.assertRaises((ValueError, KeyError)):
                gui.assess(folder, gui.sha(file.read_bytes()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--show", action="store_true")
    args, rest = parser.parse_known_args()
    ARCHIVE, SHOW = args.archive, args.show
    unittest.main(argv=[sys.argv[0], *rest])
