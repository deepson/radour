# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline strategy tests. Optional --box verifies existing release 47 reports."""
import argparse
from copy import deepcopy
import io
import itertools
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from contextlib import redirect_stdout

HERE = Path(__file__).resolve().parent
BASE = "4a136bf4e358512f19d57cc9b1b043eec8dadf1a"
BOX = None


def prepare(root):
    """Assemble read-only analysis sources for the pre-integration lane."""
    dist = root / "distribution"
    dist.mkdir()
    (root / "wine_probe").mkdir()
    for part in ("distribution/groups.py", "distribution/rt_compare.py", "wine_probe/series.py",
                 "wine_probe/sched_report.py", "wine_probe/breakdown.py", "wine_probe/breakdown_report.py",
                 "wine_probe/runner.py"):
        (root / part).write_bytes(subprocess.check_output(
            ["git", "show", f"{BASE}:tools/lab/{part}"], cwd=HERE))
    for name in ("group_strategy.py", "group_strategy_example.json", "group_families.py",
                 "group_readiness.py", "host_evidence.py"):
        shutil.copyfile(HERE / name, dist / name)
    return dist


def setUpModule():
    global s, dist, h
    dist = HERE
    if not (dist / "rt_compare.py").is_file():
        temp = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(temp.cleanup)
        dist = prepare(Path(temp.name))
    keys = ("group_strategy", "host_evidence", "groups", "rt_compare", "group_families", "group_readiness")
    saved = {k: sys.modules.pop(k) for k in keys if k in sys.modules}
    old_path = sys.path.copy()

    def restore():
        for key in keys:
            sys.modules.pop(key, None)
        sys.modules.update(saved)
        sys.path[:] = old_path

    unittest.addModuleCleanup(restore)
    sys.path.insert(0, str(dist))
    import group_strategy as s
    h = s.he


def example():
    return json.loads((HERE / "group_strategy_example.json").read_bytes())


def rows(data, failed=None):
    return s.strategy(data, failed)["profiles"][0]["segments"]


def fixture(data):
    # Synthetic data in memory exercises the contract only. Never publish as measurements.
    profile = data["profiles"][0]
    draft = s.strategy(data)["profiles"][0]
    inv = draft["measurement_inventory"]
    graphs = {}
    for row in draft["segments"]:
        if "chain" in row:
            name = row["chain"]
            inv["chains"][name]["compatible"] = True
            graphs[name] = dict(graph_sha256=row["graph_sha256"], features=row["features"],
                                checks={p: dict.fromkeys(h.BASE | set(row["features"]), True)
                                        for p in row["modules"]},
                                pairs=dict(open=list(range(1, 6)), closed=list(range(6, 11))))
    project = dict(schema_version=1, inventory=inv, graphs=graphs, environment_sha256=profile["environment_sha256"])
    bundle = profile["bundle"] = dict(project=project, evidence={})
    safety = profile["safety"] = dict(rt={}, faults={})
    for name, manifest in h.manifests(project).items():
        trials = h.rt_compare.example()
        trials["source"] = "measured"
        for side in trials["profiles"].values():
            side["runtime"] = profile["runtime"]
        for run in trials["runs"]:
            run["conditions"].update(manifest_sha256=manifest, instances=len(inv["chains"][name]["members"]))
        bundle["evidence"][name] = dict(trials=trials)
    for row in draft["segments"]:
        if "chain" in row:
            for slot in row["slots"]:
                safety["faults"][slot["id"]] = dict.fromkeys(s.FAULT_CHECKS, True)
    refresh(profile)


def refresh(profile):
    for name, evidence in profile["bundle"]["evidence"].items():
        trials = evidence["trials"]
        evidence["report"] = h.rt_compare.compare(trials)
        evidence["resources"] = [dict(pair=r["pair"], side=r["side"], run_sha256=h.digest(r),
                                      cpu_us=100 if r["side"] == "A" else 90, rss_kib=1000)
                                 for r in trials["runs"]]
        profile["safety"]["rt"][name] = {
            h.digest(r): dict(dict.fromkeys(s.RT_CHECKS, True), processing_p999_ns=350000,
                              processing_max_ns=500000, wake_p999_ns=50000) for r in trials["runs"]}
    profile["safety"]["bundle_sha256"] = h.digest(profile["bundle"])


class Strategy(unittest.TestCase):
    def setUp(self):
        self.data = example()
        self.p, self.control = self.data["profiles"]
        self.track = self.p["tracks"][0]
        self.mods = self.p["modules"]

    def test_example_protects_recording_and_same_dll(self):
        result = s.strategy(self.data)
        self.assertFalse(result["auto_grouping_allowed"])
        a, b = result["profiles"]
        self.assertEqual(a["decision"], "measure_only")
        self.assertEqual(b["decision"], "blocked")
        self.assertEqual(b["segments"][0]["reasons"], ["gain"])
        eq, first, second, other, gate = a["segments"]
        self.assertEqual(eq["reasons"], ["tracks"])
        self.assertEqual(len(eq["tracks"]), 2)
        self.assertEqual(other["reasons"], ["tracks", "live"])
        self.assertEqual(gate["reasons"], ["live"])
        self.assertEqual([len(x["slots"]) for x in (first, second)], [2, 2])
        self.assertTrue(all(not c["compatible"] for c in a["measurement_inventory"]["chains"].values()))

    def test_gain_veto_survives_extra_module(self):
        self.control["max_instances"] = 5
        mod = deepcopy(self.mods["Warm.so"])
        mod["target"] = self.control["prefix"] + "/drive_c/FX/Warm.dll"
        self.control["modules"]["Warm.so"] = mod
        self.control["tracks"][0]["slots"].append(dict(id="test-5", module="Warm.so", name="Warm"))
        result = s.strategy(self.data)["profiles"][1]
        self.assertEqual(result["decision"], "blocked")
        self.assertFalse(result["measurement_inventory"]["chains"])

    def test_partition_against_exhaustive_cuts(self):
        # Independent oracle for VST2 with repeats, all subsets of the four possible cuts.
        for paths in itertools.product(("Ess.so", "Warm.so", "Gain.so"), repeat=5):
            best = (0, 0)
            for cuts in itertools.product((False, True), repeat=4):
                edges = [0] + [n for n, cut in enumerate(cuts, 1) if cut] + [5]
                chunks = [paths[i:j] for i, j in zip(edges, edges[1:])]
                if any(len(part) > 3 or (len(part) > 1 and
                        any(paths.count(p) != part.count(p) for p in part)) for part in chunks):
                    continue
                best = max(best, (5 - len(chunks), -sum(len(c) * (len(c) - 1) for c in chunks)))
            self.track["slots"] = [dict(module=p) for p in paths]
            parts = list(s.partition(self.track, self.p, dict.fromkeys(paths, [])))
            score = (sum(x[3] for x in parts), -sum((j-i) * (j-i-1) for i, j, _, _ in parts))
            self.assertEqual(score, best, paths)

    def test_failure_does_not_skip_over_slot(self):
        result = s.strategy(self.data, "anna-comp")
        self.assertEqual(result["interrupted_if_grouped"], ["anna-de", "anna-comp"])
        segments = result["profiles"][0]["segments"]
        self.assertIn("failed", segments[2]["reasons"])
        self.assertEqual([r["modules"] for r in segments if "chain" in r],
                         [{"Gain.so": "Gain", "Warm.so": "Warm"}])
        with self.assertRaises(ValueError):
            s.strategy(self.data, "missing")

    def test_transitive_failure_across_profiles(self):
        self.mods["Warm.so"]["sha256"] = self.mods["VoiceEQ.so"]["sha256"]
        self.control["modules"]["Gain64.so"]["id"] = "WARM"
        report = s.strategy(self.data, "boris-eq")
        failed = {r["slots"][0]["id"] for p in report["profiles"] for r in p["segments"]
                  if "failed" in r["reasons"]}
        self.assertEqual(failed, {"anna-eq", "boris-eq", "anna-sat", "test-1", "test-2", "test-3", "test-4"})

    def test_aliases_and_manual_exclusions(self):
        for field in ("sha256", "id", "target"):
            data = deepcopy(self.data)
            mods = data["profiles"][0]["modules"]
            mods["Ess.so"][field] = mods["VoiceEQ.so"][field]
            self.assertIn("alias", rows(data)[1]["reasons"])
        for state in ("unknown", "isolated", "failed"):
            self.mods["Ess.so"]["state"] = state
            self.assertIn(state, rows(self.data)[1]["reasons"])

    def test_repeated_dll_cannot_be_split(self):
        self.data["profiles"] = [self.control]
        self.control["modules"]["Gain64.so"]["sha256"] = "3" * 64
        self.assertEqual(rows(self.data)[0]["potential_workers_saved"], 3)
        self.control["max_instances"] = 3
        self.assertTrue(all("repeat" in r["reasons"] for r in rows(self.data)))
        self.track["slots"][-1]["module"] = "Ess.so"
        self.data["profiles"] = [self.p]
        self.assertEqual([r["slots"][0]["id"] for r in rows(self.data) if "chain" in r], ["anna-comp"])

    def test_vst3_and_clap_repeats(self):
        self.data["profiles"] = [self.control]
        mod = self.control["modules"].pop("Gain64.so")
        mod["sha256"] = "0" * 64
        for suffix, reason in (("vst3", "single"), ("clap", "clap")):
            name = "Test." + suffix
            mod["target"] = self.control["prefix"] + "/drive_c/FX/" + name
            self.control["modules"] = {name: mod}
            for slot in self.control["tracks"][0]["slots"]:
                slot["module"] = name
            self.assertTrue(all(reason in r["reasons"] for r in rows(self.data)))

    def test_one_way_conflict_and_frame_rate(self):
        self.mods["Level.so"]["conflicts"] = ["Ess.so"]
        self.assertIn("conflict", rows(self.data)[1]["reasons"])
        del self.mods["Level.so"]["conflicts"]
        self.mods["Ess.so"]["options"] = dict(frame_rate=30)
        self.assertIn("conflict", rows(self.data)[1]["reasons"])

    def test_reject_ambiguous_or_incompatible_profiles(self):
        for obj, key, value in ((self.mods["Ess.so"], "bitness", 32), (self.p, "max_instances", 17),
                                (self.control, "source_pin", self.p["source_pin"]),
                                (self.track["slots"][0], "id", "boris-eq"),
                                (self.mods["Ess.so"], "target", "/demo/studio/drive_c/../X.dll"),
                                (self.mods["Ess.so"], "sha256", "x"), (self.p, "apply", True)):
            with self.subTest(key=key), patch.dict(obj, {key: value}), self.assertRaises(ValueError):
                s.strategy(self.data)

    def test_read_only_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            cmd = [sys.executable, "-I", "-B", "-S", str(dist / "group_strategy.py")]
            run = subprocess.run(cmd + ["--json"], cwd=tmp, input=h.canonical(self.data),
                                 check=True, capture_output=True)
            self.assertEqual(json.loads(run.stdout), s.strategy(self.data))
            self.assertNotIn(b"toml", run.stdout)
            self.assertEqual(subprocess.run(cmd, cwd=tmp, capture_output=True,
                                            input=b'{"schema_version":1,"schema_version":1,"profiles":[]}').returncode, 2)
            self.assertEqual(list(Path(tmp).iterdir()), [])


class Admission(unittest.TestCase):
    def setUp(self):
        self.data = example()
        self.p = self.data["profiles"][0]
        fixture(self.data)
        self.bundle = self.p["bundle"]
        self.safety = self.p["safety"]
        self.first = next(iter(self.bundle["evidence"]))
        self.trials = self.bundle["evidence"][self.first]["trials"]

    def result(self):
        return s.strategy(self.data)["profiles"][0]

    def test_complete_contract_manual_review_only(self):
        before = deepcopy(self.data)
        result = self.result()
        self.assertEqual(result["decision"], "review", result["explanation"])
        self.assertEqual(self.data, before)
        self.assertEqual(result["segments"][1]["summary"]["B"], dict(worst_p999_ns=450000, peak_pss_kib=300000))
        self.assertTrue(all(r["decision"] == "review" for r in result["segments"] if "chain" in r))
        self.assertEqual(s.strategy(self.data, "anna-comp")["profiles"][0]["decision"], "measure_only")

    def test_other_profile_incident_does_not_revoke_independent_review(self):
        result = s.strategy(self.data, "test-1")
        self.assertEqual(result["profiles"][0]["decision"], "review")

    def test_failures_block_whole_partition(self):
        for key in s.FAULT_CHECKS:
            with patch.dict(self.safety["faults"]["anna-de"], {key: False}):
                self.assertEqual(self.result()["decision"], "blocked")
        del self.safety["faults"]["anna-de"]
        self.assertEqual(self.result()["decision"], "blocked")

    def test_unknown_rt_or_worse_tail(self):
        run = self.trials["runs"][1]
        entry = self.safety["rt"][self.first][h.digest(run)]
        for field in s.RT_CHECKS | s.TIMES:
            with patch.dict(entry, {field: entry[field] + 1 if field in s.TIMES else 1}):
                self.assertEqual(self.result()["decision"], "blocked")
        del self.safety["rt"][self.first][h.digest(run)]
        self.assertEqual(self.result()["decision"], "blocked")

    def test_reject_stale_environment_graph_or_safety(self):
        for obj, key, new in ((self.p, "environment_sha256", "9" * 64),
                              (self.p["tracks"][1], "usage", "monitor"),
                              (self.p["tracks"][0], "features", ["sidechain"]),
                              (self.safety, "bundle_sha256", "0" * 64)):
            with patch.dict(obj, {key: new}):
                self.assertEqual(self.result()["decision"], "blocked")
        self.p["tracks"][0]["slots"][1:3] = reversed(self.p["tracks"][0]["slots"][1:3])
        self.assertEqual(self.result()["decision"], "blocked")

    def test_xrun_synthetic_and_pss_loss(self):
        for obj, key, value in ((self.trials["runs"][0], "xruns", 1),
                                (self.trials["runs"][1], "pss_peak_kib", 390000),
                                (self.trials, "source", "synthetic")):
            with patch.dict(obj, {key: value}):
                refresh(self.p)
                result = self.result()
                self.assertEqual(result["decision"], "blocked")
                if key == "xruns":
                    self.assertIn("срыв звука", result["explanation"])

    def test_reserve_required_for_isolated_too(self):
        for run in self.trials["runs"]:
            if run["side"] == "A":
                run["finish_ns"][-2][0] = 2410000
                run["finish_ns"][-1][0] = 2450000
        refresh(self.p)
        result = self.result()
        self.assertEqual(result["decision"], "blocked")
        self.assertIn("10%", result["explanation"])


class Field(unittest.TestCase):
    def test_release47(self):
        if BOX is None:
            self.skipTest("Передайте --box для повторной сверки архивов 47")
        out = io.StringIO()
        with patch.object(subprocess, "Popen", side_effect=AssertionError("только чтение")), redirect_stdout(out):
            self.assertEqual(s.main(["--box", str(BOX), "--example", "--json"]), 0)
        report = json.loads(out.getvalue())
        ref = report["reference"]
        self.assertEqual([(r["delta_ns"]["p50"], r["delta_ns"]["p999"]) for r in ref["unpaced"]],
                         [(-1903, 7844), (-2725, 22933), (-300, -95048)])
        self.assertTrue(all("task_churn" in r["issues"] for r in ref["unpaced"]))
        self.assertEqual(ref["paced"]["decision"], "blocked")
        by_input = {c["pairs"][0]["input"]: c for f in ref["paced"]["families"] for c in f["conditions"]}
        self.assertEqual([by_input[i]["misses"] for i in (1, 2, 3)],
                         [dict(A=0, B=0), dict(A=3, B=1), dict(A=2, B=0)])
        self.assertEqual([[p["delta"]["p999_ns"] for p in by_input[i]["pairs"]] for i in (2, 3)],
                         [[436633, -379214], [-96591, 245098]])
        out = io.StringIO()
        with redirect_stdout(out):
            s.explain(report)
        for fragment in ("Серия 3", "3/1", "+245.098", "-95.048", "Борис", "Объединение отклонено"):
            self.assertIn(fragment, out.getvalue())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--box", type=Path)
    args, rest = parser.parse_known_args()
    BOX = args.box
    unittest.main(argv=[sys.argv[0], *rest])
