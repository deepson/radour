# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline runner acceptance. Pass --runs DIR --series FILE to include the archived field trial."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

HERE = Path(__file__).resolve().parent
BASE = "b3c29a574149ad6f975c831a51a94ec45ad228fa"
RUNS = ARCHIVE = None


def setUpModule():
    global ready, stage, fixture, fake, series, rt
    dist = HERE
    if not (dist / "rt_compare.py").is_file():
        temp = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(temp.cleanup)
        dist = Path(temp.name) / "distribution"
        dist.mkdir()
        (dist.parent / "wine_probe").mkdir()
        for file in ("wine_probe/series.py", "wine_probe/test_series.py", "distribution/groups.py",
                     "distribution/rt_compare.py", "distribution/profile_launch.py", "distribution/windows_vst.py",
                     "distribution/test_windows_vst.py", "distribution/test_profile_launch.py"):
            (dist.parent / file).write_bytes(subprocess.check_output(
                ["git", "show", f"{BASE}:tools/lab/{file}"], cwd=HERE))
        for name in ("group_stage.py", "host_evidence.py", "group_readiness.py"):
            shutil.copyfile(HERE / name, dist / name)
        names = {path.stem for path in dist.glob("*.py")}
        saved = {key: sys.modules.pop(key) for key in names if key in sys.modules}

        def restore():
            for key in names:
                sys.modules.pop(key, None)
            sys.modules.update(saved)

        unittest.addModuleCleanup(restore)
    sys.path.insert(0, str(dist))
    unittest.addModuleCleanup(sys.path.remove, str(dist))
    import group_readiness as ready
    import group_stage as stage
    import test_profile_launch as fixture
    fake = ready.sibling("../wine_probe/test_series.py")
    series = ready.sibling("../wine_probe/series.py")
    rt = stage.he.rt_compare


def check_rejection(case, folder, report):
    """Use actual downstream validators without inventing compatible graphs or missing metrics."""
    lab = fixture.LaunchTests()
    case.addCleanup(lab.doCleanups)
    lab.setUp()
    case.addCleanup(lab.tearDown)
    before = fixture.snapshot(lab.base)
    args = SimpleNamespace(root=lab.root, source=lab.first, sha256=stage.launch.vst.digest(
        lab.first / "profile.json"), revision="stage-refused", review=False, stage=False,
                           rollback=None, verify=None, accept_shared_failure=None)
    inspection = stage.process(args)
    inventory = inspection["inventory"]
    meta = json.loads((lab.first / "profile.json").read_bytes())
    first = next(Path(t) for t in meta["targets"] if t.lower().endswith(".dll"))
    kind, wrapper, _, _ = stage.route(first, list(map(Path, meta["sources"])))
    case.assertEqual(kind, "vst2")
    case.assertNotEqual(stage.launch.vst.digest(first), report["gain_sha256"])
    case.assertNotEqual(inventory["plugins"][str(wrapper)]["runtime"], report["runtime_sha256"])
    # The mock PE is deliberately NOT Lab Gain. It cannot inherit Lab Gain's compatibility.
    members = [str(wrapper)] * report["instances"]
    inventory["chains"]["voice"] = dict(members=members, rate=report["sample_rate"],
                                        block=report["block_size"], compatible=False)
    plan = stage.groups.plan(inventory)
    case.assertIn("instances=4 baseline=4", plan.toml)
    case.assertEqual(plan.reasons["voice"], "conflict")
    case.assertNotIn("group =", plan.toml)
    case.assertEqual(inspection["evidence"], "none")

    source = series.analyze([folder])
    runs = []
    for row in source["groups"][0]["runs"]:
        raw = ready.read_run(series, folder, row)
        trial = ready.partial_run(row, raw)
        case.assertIsNone(trial["xruns"])
        case.assertNotIn("gui_checks", trial)
        case.assertNotIn("manifest_sha256", trial["conditions"])
        case.assertNotIn("resource_samples", trial)
        with case.assertRaises(ValueError):
            rt.validate_run(trial)
        runs.append(trial)
    with case.assertRaises(ValueError):
        rt.compare(dict(runs=runs))
    with case.assertRaises(ValueError):
        rt.compare(source)
    draft = dict(project=dict(schema_version=1, inventory=inventory, graphs={}),
                 evidence=dict(voice=dict(trials=dict(runs=runs))))
    with case.assertRaisesRegex(ValueError, "environment_sha256"):
        stage.he.evaluate(draft)
    draft["toml"] = plan.toml
    args.review = True
    with case.assertRaisesRegex(ValueError, "environment_sha256"):
        stage.process(args, draft)
    args.review = False
    args.stage = True
    with case.assertRaisesRegex(ValueError, "risk acceptance"):
        stage.process(args, draft)
    args.accept_shared_failure = "not-approved"
    with case.assertRaisesRegex(ValueError, "environment_sha256"):
        stage.process(args, draft)
    case.assertFalse((lab.base / args.revision).exists())
    case.assertEqual(fixture.snapshot(lab.base), before)
    lab.spawn.assert_not_called()


class ReadinessTests(unittest.TestCase):
    def setUp(self):
        self.temp = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(self.temp) / "trial"
        self.data = fake.make_report(self.root)
        self.archive = Path(self.temp) / "series.json"
        fake.save(self.archive, series.analyze([self.root]))

    def test_changed_sidecar_during_analysis_is_rejected(self):
        row = series.analyze([self.root])["groups"][0]["runs"][0]
        path = self.root / row["file"]
        path.write_bytes(path.read_bytes() + b" ")
        with self.assertRaisesRegex(ValueError, "Изменился исходный JSON"):
            ready.read_run(series, self.root, row)

    def test_partial_series_cannot_stage(self):
        result = ready.assess(self.root, self.archive)
        self.assertFalse(result["auto_grouping_allowed"])
        self.assertEqual(result["decision"], "blocked")
        self.assertFalse(result["archive"]["legacy"])
        codes = {g["code"] for g in result["gaps"]}
        self.assertTrue({"few_pairs", "short_run", "deadline", "low_headroom", "xruns_unknown",
                         "no_gui_series", "cpu_missing", "rss_missing", "manifest", "approval"} <= codes)
        self.assertTrue({"gui_" + key for key in rt.GUI} <= codes)
        self.assertNotIn("worse_p999_ns", codes)
        check_rejection(self, self.root, result)

    def test_incomplete_sampling_is_not_zero_or_a_saving(self):
        empty = Path(self.temp) / "empty"
        fake.make_report(empty, order="BA", empty=True)
        result = ready.assess(empty)
        self.assertIn("incomplete_pss", {g["code"] for g in result["gaps"]})
        pair = result["pairs"][0]
        self.assertEqual(pair["order"], "BA")
        self.assertIsNone(pair["B"]["hosts_pss_peak_kib"])
        self.assertNotIn("hosts_pss_peak_kib", pair["delta"])

    def test_archive_cannot_relabel_or_hide_bad_results(self):
        source = json.loads(self.archive.read_bytes())
        for field in ("report_sha256", "build_sha256"):
            saved = deepcopy(source)
            saved["inputs"][0][field] = "0" * 64
            fake.save(self.archive, saved)
            with self.assertRaises(ValueError):
                ready.assess(self.root, self.archive)
        source["auto_grouping_allowed"] = True
        fake.save(self.archive, source)
        with self.assertRaises(ValueError):
            ready.assess(self.root, self.archive)

    def test_refuse_tampering_and_missing_files(self):
        raw = self.root / "01-1-isolated.json"
        original = raw.read_bytes()
        data = json.loads(original)
        for key, wrong in (("xruns", 0), ("gui", True), ("finish_ns", [[1, 128]]),
                           ("restored_sha256", "f" * 64), ("dropped", 1)):
            fake.save(raw, {**data, key: wrong})
            with self.subTest(key=key), self.assertRaises(ValueError):
                ready.assess(self.root)
        raw.write_bytes(original)
        log = raw.with_suffix(".log")
        log.write_text(log.read_text().replace("Gain.dll", "Other.dll"))
        with self.assertRaises(ValueError):
            ready.assess(self.root)
        log.unlink()
        with self.assertRaises(OSError):
            ready.assess(self.root)

    def test_cli_is_read_only_and_refuses_duplicate_keys(self):
        before = fixture.snapshot(self.root)
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ready.main([str(self.root), "--series", str(self.archive), "--json"]), 1)
        self.assertEqual(json.loads(out.getvalue())["decision"], "blocked")
        self.assertEqual(fixture.snapshot(self.root), before)
        self.archive.write_text('{"schema":"v1","schema":"v1"}')
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as exc:
            ready.main([str(self.root), "--series", str(self.archive)])
        self.assertEqual(exc.exception.code, 2)


class LiveControlledTests(unittest.TestCase):
    def setUp(self):
        if RUNS is None:
            self.skipTest("supply --runs live-controlled-2 --series series-02/series.json")
        self.result = ready.assess(RUNS, ARCHIVE)

    def test_exact_recorded_trials_and_sign(self):
        result = self.result
        self.assertEqual(result["report_sha256"], "e744f3db4e9b93d7ed3e3dc7976f6d9dda5e4cb00fe55547449eb5db25cdbc5e")
        self.assertEqual(result["archive"]["sha256"], "3bb608e26d5133d25bab89abb6b9abbc30d6d3847ad2a7926e157e64212f46ff")
        self.assertTrue(result["archive"]["legacy"])
        self.assertEqual(result["headless_pairs"], 2)
        self.assertEqual(result["eligible_pairs"], {"open": 0, "closed": 0})
        self.assertEqual((result["sample_rate"], result["block_size"], result["cycles"],
                          result["minimum_cycles"]), (48000, 128, 10000, 112500))
        self.assertEqual([p["order"] for p in result["pairs"]], ["AB", "BA"])
        for field, expected in {
            "p999_ns": [163851, 43082], "processing_p999_ns": [-18224, -17933],
            "wake_p999_ns": [153314, 70854], "hosts_pss_peak_kib": [-30088, -36238],
            "outliers": [-28, 16], "p99_ns": [-2902, 1533], "max_ns": [-159157, 222646],
        }.items():
            self.assertEqual([p["delta"][field] for p in result["pairs"]], expected)
        for pair, counts in zip(result["pairs"], [(507, 516), (506, 515)], strict=True):
            self.assertEqual(tuple(pair[s]["host_pss_samples"] for s in "AB"), counts)
            self.assertEqual(tuple(pair[s]["hosts_max"] for s in "AB"), (4, 1))
            for side in "AB":
                self.assertIsNone(pair[side]["xruns"])
                self.assertEqual(pair[side]["deadline_misses"], 0)

    def test_field_trial_rejected_before_publication(self):
        self.assertEqual(self.result["decision"], "blocked")
        out = io.StringIO()
        with redirect_stdout(out):
            ready.human(self.result)
        for text in ("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО", "+163.851", "+43.082", "112500", "xruns = null"):
            self.assertIn(text, out.getvalue())
        gaps = self.result["gaps"]
        for code in ("worse_p999_ns", "unequal_samples"):
            self.assertEqual([g["pair"] for g in gaps if g["code"] == code], [1, 2])
        for code in ("worse_p95_ns", "worse_p99_ns", "worse_max_ns", "worse_outliers"):
            self.assertEqual([g["pair"] for g in gaps if g["code"] == code], [2])
        self.assertTrue({"few_pairs", "no_gui_series", "short_run", "scope", "session",
                         "resource_binding", "capabilities"} <= {g["code"] for g in gaps})
        check_rejection(self, RUNS, self.result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--runs", type=Path)
    parser.add_argument("--series", type=Path)
    args, rest = parser.parse_known_args()
    RUNS, ARCHIVE = args.runs, args.series
    if bool(RUNS) != bool(ARCHIVE):
        parser.error("--runs and --series must be supplied together")
    unittest.main(argv=[sys.argv[0], *rest])
