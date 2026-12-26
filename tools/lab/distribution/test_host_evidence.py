# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic trials only. No DAW, plugins, runtime, devices or live configuration."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest

HERE = Path(__file__).resolve().parent
ONE, TWO = 'Озвучка/Голос "А".vst3', 'FX/Trim.clap'


def setUpModule():
    global h, tool
    tool = HERE / "host_evidence.py"
    if not (HERE / "rt_compare.py").is_file():
        # This lane predates integration of lab/inserts. Test against the exact
        # reviewed comparator in an ephemeral directory. No production fallback.
        stage = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(stage.cleanup)
        source = subprocess.check_output(
            ["git", "show", "639713d3cc03dac2287b85c80e0680fc65074920:tools/lab/distribution/rt_compare.py"],
            cwd=HERE)
        if hashlib.sha256(source).hexdigest() != "81bc764cf9914193402736baaea7d4860f33ca21fcef99ae08b751d4de8c8312":
            raise RuntimeError("unexpected comparator")
        tool = Path(stage.name) / tool.name
        (tool.parent / "rt_compare.py").write_bytes(source)
        for name in (tool.name, "groups.py"):
            shutil.copyfile(HERE / name, tool.parent / name)
    sys.path.insert(0, str(tool.parent))
    unittest.addModuleCleanup(sys.path.remove, str(tool.parent))
    import host_evidence as h


def project():
    spec = dict(runtime="wine-demo", prefix="private", bitness=64, build="build-1")
    inventory = dict(version=1, root_id="lab", host="daw+bridge-1",
                     plugins={ONE: dict(spec, options=dict(hide_daw=True)), TWO: dict(spec)},
                     chains=dict(voice=dict(members=[ONE, TWO, TWO], compatible=True,
                                            rate=48000, block=128)))
    graph = dict(graph_sha256="7" * 64, features=["sidechain"],
                 checks={p: dict.fromkeys(h.BASE | {"sidechain"}, True) for p in (ONE, TWO)},
                 pairs=dict(open=[1, 2, 3, 4, 5], closed=[6, 7, 8, 9, 10]))
    return dict(schema_version=1, inventory=inventory, environment_sha256="8" * 64,
                graphs=dict(voice=graph))


def refresh(bundle):
    trials = bundle["trials"]
    bundle["report"] = h.rt_compare.compare(trials)
    bundle["resources"] = [
        dict(pair=r["pair"], side=r["side"], run_sha256=h.digest(r),
             cpu_us=100 if r["side"] == "A" else 90, rss_kib=1000 if r["side"] == "A" else 900)
        for r in trials["runs"]]


def fixture(p=None):
    # Exercise the measured branch in memory only. Never publish as measurements.
    p = project() if p is None else p
    data = dict(project=p, evidence={})
    for name, manifest in h.manifests(p).items():
        trials = h.rt_compare.example()
        trials["source"] = "measured"
        for run in trials["runs"]:
            run["conditions"].update(manifest_sha256=manifest, instances=3)
        data["evidence"][name] = bundle = dict(trials=trials)
        refresh(bundle)
    return data


def cli(data, *args, cwd=None):
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(tool), *args],
                          input=data if type(data) is bytes else h.canonical(data),
                          capture_output=True, cwd=cwd)


class HostEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.data = fixture()
        self.p = self.data["project"]
        self.inv = self.p["inventory"]
        self.g = self.p["graphs"]["voice"]
        self.bundle = self.data["evidence"]["voice"]
        self.trials = self.bundle["trials"]
        self.runs = self.trials["runs"]

    def reject(self, pattern=None):
        with self.assertRaisesRegex(ValueError, pattern or "."):
            h.evaluate(self.data)

    def test_positive_ten_pairs_and_strict_plan(self):
        original = deepcopy(self.data)
        self.bundle["resources"].reverse()
        result, plan = h.evaluate(self.data)
        self.assertEqual(result["decision"], "project_candidate")
        self.assertEqual(result["manifests"], h.manifests(self.p))
        self.assertEqual(plan.reasons, {"voice": "saving"})
        rules = tomllib.loads(plan.toml)
        self.assertEqual(rules[ONE], dict(hide_daw=True, group=result["groups"]["voice"]))
        self.assertEqual(rules[TWO], dict(group=rules[ONE]["group"]))
        self.assertEqual(h.evaluate(original), (result, plan))
        self.assertNotIn("evidence", self.inv["chains"]["voice"])
        self.assertEqual(json.loads(cli(self.p, "--manifests").stdout)["manifests"], result["manifests"])

    def test_real_compare_json_cli_round_trip(self):
        comparison = subprocess.run([sys.executable, "-I", "-S", "-B", str(tool.with_name("rt_compare.py")),
                                     "-", "--json"], input=h.canonical(self.trials), capture_output=True,
                                    check=True)
        self.bundle["report"] = json.loads(comparison.stdout)
        self.assertEqual(json.loads(cli(self.data).stdout)["decision"], "project_candidate")
        self.runs[0]["xruns"] = 1
        self.assertEqual(cli(self.data).returncode, 2)

    def test_multiple_graphs_are_independent_and_atomic(self):
        inv = self.inv
        inv["plugins"]["a.so"] = deepcopy(inv["plugins"][ONE])
        inv["plugins"]["b.so"] = deepcopy(inv["plugins"][TWO])
        inv["chains"]["second"] = dict(inv["chains"]["voice"], members=["a.so", "a.so", "b.so"])
        self.p["graphs"]["second"] = dict(self.g, graph_sha256="9" * 64, checks={
            "a.so": self.g["checks"][ONE], "b.so": self.g["checks"][TWO]})
        self.data = fixture(self.p)
        groups = h.evaluate(self.data)[0]["groups"]
        self.assertNotEqual(groups["voice"], groups["second"])
        self.p["graphs"]["second"]["graph_sha256"] = "6" * 64
        self.data["evidence"]["second"] = fixture(self.p)["evidence"]["second"]
        self.reject("different manifest")
        del self.data["evidence"]["second"]
        self.reject()

    def test_export_is_new_project_only(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            self.assertEqual(cli(self.data, cwd=work).returncode, 0)
            for name in ("yabridge.toml", "../out.plan.toml", "/bad.plan.toml", ""):
                self.assertEqual(cli(self.data, "--write-plan", name, cwd=work).returncode, 2)
            self.assertEqual(list(folder.iterdir()), [])
            path = folder / "test.plan.toml"
            out = cli(self.data, "--write-plan", path.name, cwd=work)
            self.assertEqual(out.returncode, 0, out.stderr)
            raw = path.read_bytes()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), json.loads(out.stdout)["toml_sha256"])
            self.assertEqual(cli(self.data, "--write-plan", path.name, cwd=work).returncode, 2)
            link = folder / "link.plan.toml"
            link.symlink_to(path)
            self.assertEqual(cli(self.data, "--write-plan", link.name, cwd=work).returncode, 2)
            self.assertEqual(path.read_bytes(), raw)

    def test_toml_empty_name_is_a_real_danger(self):
        result, plan = h.evaluate(self.data)
        group = result["groups"]["voice"]
        self.assertEqual(cli(dict(self.data, toml=plan.toml), "--check-plan").returncode, 0)
        for replacement in ("", "  ", "\\u0020"):
            changed = plan.toml.replace(group, replacement)
            out = cli(dict(self.data, toml=changed), "--check-plan")
            self.assertEqual(out.returncode, 2)
            self.assertIn(b"dangerous empty yabridge group", out.stderr)
        for changed in (plan.toml.replace(group, "other"), plan.toml.replace("true", "1"),
                        plan.toml + '\n["*.so"]\n', plan.toml.replace(f'group = "{group}"', "")):
            with self.assertRaises(ValueError):
                h.validate_toml(changed, self.inv, result["groups"])

    def test_absence_is_required_for_independent_module(self):
        self.inv["plugins"]["solo.so"] = dict(self.inv["plugins"][TWO], mode="isolated")
        self.inv["chains"]["solo"] = dict(self.inv["chains"]["voice"], mode="isolated", members=["solo.so"])
        self.data = fixture(self.p)
        # The pre-integration generator emits group="" here. Reject that output.
        if "group" in tomllib.loads(h.groups.plan(self.inv).toml)["solo.so"]:
            self.reject("dangerous empty")
        else:
            result, plan = h.evaluate(self.data)
            self.assertEqual(tomllib.loads(plan.toml)["solo.so"], {})
            with self.assertRaisesRegex(ValueError, "dangerous empty"):
                unsafe = plan.toml.replace('["solo.so"]', '["solo.so"]\ngroup = ""')
                h.validate_toml(unsafe, self.inv, result["groups"])

    def test_negative_synthetic_and_forged_decision_do_not_export(self):
        self.trials["source"] = "synthetic"
        refresh(self.bundle)
        self.reject("simulation")
        self.bundle["report"]["recommendation"] = "consider_B_for_validation"
        with tempfile.TemporaryDirectory() as work:
            out = cli(self.data, "--write-plan", "never.plan.toml", cwd=work)
            self.assertEqual(out.returncode, 2)
            self.assertEqual(out.stdout, b"")
            self.assertEqual(list(Path(work).iterdir()), [])

    def test_report_and_json_type_integrity(self):
        for key, value in [("consistent_resource_gain", 1), ("source", "synthetic"), ("pairs", 11)]:
            report = self.bundle["report"]
            saved = report[key]
            report[key] = value
            self.reject("mismatch")
            report[key] = saved
        self.bundle["report"]["groups"][1]["results"][3]["B"]["p999_ns"] += 1
        self.reject("mismatch")
        self.assertEqual(cli(b'{"project":0,"project":1}').returncode, 2)

    def test_stale_environment_graph_and_policy(self):
        for obj, key, wrong in [
            (self.p, "environment_sha256", "9" * 64), (self.g, "graph_sha256", "5" * 64),
            (self.inv, "host", "new"), (self.inv, "root_id", "other"),
            (self.inv["plugins"][ONE], "build", "new"), (self.inv["plugins"][ONE], "prefix", "other"),
            (self.inv["plugins"][ONE], "bitness", 32), (self.inv["plugins"][TWO], "mode", "isolated"),
            (self.inv["chains"]["voice"], "mode", "isolated"), (self.inv, "max_instances", 2),
            (self.inv["chains"]["voice"], "evidence", None),
            (self.inv["chains"]["voice"], "compatible", False),
            (self.inv["chains"]["voice"], "members", [TWO, ONE, TWO]),
            (self.inv["plugins"][TWO], "conflicts", [ONE]),
            (self.g["checks"][ONE], "audio", 1), (self.g["checks"][TWO], "sidechain", False),
            (self.g, "features", ["unknown"]), (self.g, "checks", {}),
        ]:
            with self.subTest(key=key):
                before = obj.copy()
                obj[key] = wrong
                self.reject()
                obj.clear()
                obj.update(before)
        self.inv["chains"]["other"] = dict(self.inv["chains"]["voice"], mode="isolated")
        self.reject()

    def test_incomplete_or_substituted_series(self):
        original = deepcopy(self.trials)
        for runs in (self.runs[:-1], self.runs[:-2], self.runs[:10], self.runs * 2):
            self.bundle["trials"] = dict(original, runs=runs)
            with self.assertRaises(ValueError):
                refresh(self.bundle)
                h.evaluate(self.data)
        self.bundle["trials"] = original
        for row in original["runs"]:
            if row["pair"] == 10:
                row["pair"] = 100
        refresh(self.bundle)
        self.reject()
        self.g["pairs"]["open"] = [1, 2, 3, 4]
        self.reject("five")

    def test_one_bad_run_vetoes_even_explicit_sharing(self):
        self.inv["chains"]["voice"]["mode"] = "shared"
        manifest = h.manifests(self.p)["voice"]
        for run in self.runs:
            run["conditions"]["manifest_sha256"] = manifest
        for change in (dict(xruns=1), dict(restored_sha256="d" * 64), dict(pcm_sha256="f" * 64),
                       dict(gui_checks=dict(self.runs[1]["gui_checks"], paint=False)),
                       dict(pss_peak_kib=399999), dict(processes_peak=6),
                       dict(finish_ns=[[300000, 112499], [3000000, 1]]),
                       dict(dropped=1, finish_ns=[[300000, 112499]])):
            with self.subTest(change=change):
                old = self.runs[1]
                self.runs[1] = dict(old, **change)
                refresh(self.bundle)
                self.reject()
                self.runs[1] = old

    def test_profiles_must_match_direction_and_runtime(self):
        profiles = self.trials["profiles"]
        profiles["A"], profiles["B"] = profiles["B"], profiles["A"]
        refresh(self.bundle)
        self.reject()
        for side in ("A", "B"):
            profiles[side]["runtime"] = "proton"
        profiles["A"], profiles["B"] = profiles["B"], profiles["A"]
        refresh(self.bundle)
        self.reject()

    def test_plan_conditions_and_cross_gui_stability(self):
        for key, value in [("sample_rate", 44100), ("block_size", 256), ("instances", 2),
                           ("manifest_sha256", "f" * 64)]:
            for run in self.runs:
                run["conditions"][key] = value
            refresh(self.bundle)
            self.reject()
            self.bundle["trials"] = self.trials = fixture()["evidence"]["voice"]["trials"]
            self.runs = self.trials["runs"]
        for run in self.runs[10:]:
            run["pcm_sha256"] = "d" * 64
        refresh(self.bundle)
        self.reject("unstable")

    def test_short_or_sparse_measured_window(self):
        for run in self.runs:
            run.update(cycles=112499, finish_ns=[[400000 if run["side"] == "A" else 350000, 112499]])
        refresh(self.bundle)
        self.reject("short_run")
        for run in self.runs:
            run.update(cycles=112500, resource_samples=29)
            run["finish_ns"][0][1] += 1
        refresh(self.bundle)
        self.reject("sparse_resources")

    def test_cpu_rss_and_binding_are_required(self):
        for changes in (dict(cpu_us=101), dict(rss_kib=1001), dict(cpu_us=True),
                        dict(cpu_us=99, rss_kib=999), dict(run_sha256="0" * 64)):
            refresh(self.bundle)
            self.bundle["resources"][1].update(changes)
            self.reject()
        refresh(self.bundle)
        self.bundle["resources"].pop()
        self.reject()
        self.bundle["resources"].append(self.bundle["resources"][0])
        self.reject()

    def test_nanosecond_p99_regression_hidden_by_rounding(self):
        for r in self.runs:
            value = 410001 if r["side"] == "A" else 410002
            r["finish_ns"] = [[300000, 110000], [value, 2000], [500000, 500]]
        refresh(self.bundle)
        self.assertEqual(self.bundle["report"]["issues"], [])
        self.reject("worse p99")


if __name__ == "__main__":
    unittest.main()
