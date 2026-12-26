# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic project and independent offline controls. No host, engine or plugin calls."""
import argparse
from copy import deepcopy
import hashlib
import json
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
PROJECT = HERE / "demo/project.json"
PIN = "4cefa0016c7895db7095a07d5b554a58d1cb3fb78e8ab130ad7d7e2690343e37"
BOX = None
SHOW = False


def setUpModule():
    global helper, plan, tool
    sys.path.insert(0, str(HERE.parent))
    unittest.addModuleCleanup(sys.path.remove, str(HERE.parent))
    import test_group_strategy as helper
    helper.setUpModule()  # includes the reviewed groups.py and rt_compare.py on the pre-integration lane
    folder = helper.dist / HERE.name
    if folder != HERE:
        folder.mkdir()
        for name in ("plan.py", "session_graph.py"):
            shutil.copyfile(HERE / name, folder / name)
    tool = folder / "plan.py"
    sys.path.insert(0, str(folder))
    import plan_for_session.plan as plan


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def receipts(project=PROJECT, pin=PIN):
    # Exercise the measured interface solely inside the test. Do not export these fixtures.
    data, _, _ = plan.extract(project, pin)
    result = dict(project_sha256=pin, snapshots={})
    for name, scenario in data.items():
        helper.fixture(scenario)
        profile = scenario["profiles"][0]
        result["snapshots"][name] = {k: profile[k] for k in ("bundle", "safety")}
    return result


def cli(project, pin, *options):
    return subprocess.run([sys.executable, "-I", "-B", "-S", str(tool), str(project), "--confirm", pin,
                           "--json", *options], cwd=project.parent, capture_output=True)


class Saved(unittest.TestCase):
    def setUp(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.folder = shutil.copytree(PROJECT.parent, tmp / "demo")
        self.project = self.folder / "project.json"
        self.manifest = json.loads(self.project.read_bytes())

    def commit_example(self):
        self.project.write_bytes(plan.h.canonical(self.manifest))
        return sha(self.project)

    def revise(self, edit, name="dub.ardour"):
        path = self.folder / name
        tree = ET.parse(path)
        edit(tree.getroot())
        tree.write(path, encoding="utf-8")
        self.manifest["snapshots"][name] = sha(path)
        return self.commit_example()

    def test_graph_and_missing_trials(self):
        self.assertEqual(sha(self.project), PIN)
        report = plan.decide(self.project, PIN)
        self.assertEqual(report["decision"], "blocked")
        self.assertFalse(report["recommended_paths"])
        self.assertIn("один путь на разных маршрутах", report["excluded"]["Voice/EQ.so"])
        self.assertIn("приёмник sidechain", report["excluded"]["Duck.so"])
        for name, row in report["snapshots"].items():
            self.assertEqual(len(row["edges"]), 4 if name == "dub.ardour" else 3)
            request, = row["requests"].values()
            self.assertEqual(request["features"], ["sidechain"])
            self.assertEqual(request["slots"], ["12", "13"])
            self.assertFalse(next(iter(row["inventory"]["chains"].values()))["compatible"])

    def test_record_and_monitor_veto(self):
        for flag in plan.ASSURANCES:
            with patch.dict(self.manifest["confirmed"], {flag: 1}), self.assertRaises(ValueError):
                plan.decide(self.project, self.commit_example())
        for control in ("monitor", "rec-enable"):
            pin = self.revise(lambda root: root.find(f'.//Controllable[@name="{control}"]').set("value", "1"),
                              "edit.ardour" if control == "monitor" else "dub.ardour")
            with self.assertRaisesRegex(ValueError, "Запись"):
                plan.decide(self.project, pin)

    def test_unknown_uid_and_replicas(self):
        for key, value in (("count", "2"), ("custom", "1"), ("active", "0"), ("id", "31"),
                           ("type", "send"), ("unique-id", "999")):
            shutil.copyfile(PROJECT.parent / "dub.ardour", self.folder / "dub.ardour")
            pin = self.revise(lambda root: root.find('.//Processor[@id="12"]').set(key, value))
            with self.subTest(key=key), self.assertRaises(ValueError):
                plan.decide(self.project, pin)

    def test_ambiguous_path_and_identity(self):
        for obj, key, value in ((self.manifest["registry"], "Comp.so", "1001"),
                                (self.manifest["profile"]["modules"]["Comp.so"], "sha256", "2" * 64),
                                (self.manifest["profile"]["modules"]["Ess.so"], "id", "voice-3")):
            with patch.dict(obj, {key: value}), self.assertRaises(ValueError):
                plan.decide(self.project, self.commit_example())

    def test_toml_glob_order_existing_empty_group_and_options(self):
        path = self.folder / "vst2.yabridge.toml"
        initial = path.read_text()
        for text in ('["*"]' + "\n" + initial, initial + '\n["Voice"]\n', initial + 'group=""\n',
                     initial + 'group="old"\n', initial.replace("60", "30"), initial.replace("Comp", "comp")):
            path.write_text(text)
            self.manifest["configs"]["vst2"] = sha(path)
            with self.subTest(text=text), self.assertRaises(ValueError):
                plan.decide(self.project, self.commit_example())

    def test_split_at_native_boundary(self):
        def split(root):
            route = root.find(".//Route")
            amp = route.find('Processor[@type="amp"]')
            route.remove(amp)
            route.insert(list(route).index(route.find('Processor[@id="13"]')), amp)
        result = plan.decide(self.project, self.revise(split))
        self.assertFalse(result["snapshots"]["dub.ardour"]["requests"])
        self.assertTrue(any("различается" in s for s in result["problems"]))

    def test_vst3_bundle_and_separate_toml_roots(self):
        uid = "ABCD" * 8
        modules = self.manifest["profile"]["modules"]
        modules["Voice.vst3"] = mod = modules.pop("Voice/EQ.so")
        mod["target"] = "/demo/voice/drive_c/FX/Voice.vst3/Contents/x86_64-win/Voice.vst3"
        self.manifest["registry"].pop("Voice/EQ.so")
        self.manifest["registry"]["Voice.vst3"] = uid
        v2, v3 = self.folder / "vst2.yabridge.toml", self.folder / "vst3.yabridge.toml"
        v2.write_text(v2.read_text().replace('["Voice/EQ.so"]', ""))
        v3.write_text('["Voice.vst3"]\n')
        self.manifest["configs"] = dict(vst2=sha(v2), vst3=sha(v3))

        def change(root):
            for proc in root.findall('.//Processor[@unique-id="1000"]'):
                proc.attrib.update({"unique-id": uid, "type": "vst3"})
        for name in self.manifest["snapshots"]:
            pin = self.revise(change, name)
        result = plan.decide(self.project, pin, receipts(self.project, pin), transport="stopped")
        self.assertIn("Voice.vst3", result["excluded"])
        self.assertEqual(result["recommended_paths"], [["Ess.so", "Comp.so"]])
        self.manifest["configs"]["vst3"] = sha(v2)
        with self.assertRaises(ValueError):
            plan.decide(self.project, self.commit_example())

    def test_dangling_sidechain_rejected(self):
        pin = self.revise(lambda r: r.find('.//Connection[@other="Детектор/in"]').set("other", "x"))
        with self.assertRaisesRegex(ValueError, "порт"):
            plan.decide(self.project, pin)

    def test_reciprocal_and_terminal_output_required(self):
        def remove(root, expr):
            target = root.find(expr)
            for parent in root.iter():
                if target in parent:
                    parent.remove(target)
                    return
            self.fail("no element")
        for expr in ('.//Connection[@other="Анна/out"]', './/Processor[@id="15"]'):
            shutil.copyfile(PROJECT.parent / "dub.ardour", self.folder / "dub.ardour")
            pin = self.revise(lambda root: remove(root, expr))
            with self.assertRaises(ValueError):
                plan.decide(self.project, pin)

    def test_feedback_via_sidechain_rejected(self):
        def connect(root):
            for src, dst in (("Музыка/out", "Реплика/in"), ("Реплика/in", "Музыка/out")):
                ET.SubElement(root.find(f'.//Port[@name="{src}"]'), "Connection", other=dst)
        with self.assertRaisesRegex(ValueError, "cycle"):
            plan.decide(self.project, self.revise(connect))

    def test_reject_unlisted_markup_or_external_entities(self):
        path = self.folder / "edit.ardour"
        raw = path.read_bytes()
        for content in (b'<!DOCTYPE Session>' + raw, raw.replace(b"</Routes>", b"<IOPlugins/></Routes>")):
            path.write_bytes(content)
            self.manifest["snapshots"][path.name] = sha(path)
            with self.assertRaises(ValueError):
                plan.decide(self.project, self.commit_example())

    def test_reject_missing_pin_and_changed_or_linked_file(self):
        with self.assertRaises(ValueError):
            plan.decide(self.project, "a" * 64)
        path = self.folder / "edit.ardour"
        path.write_bytes(path.read_bytes() + b"\n")
        with self.assertRaises(ValueError):
            plan.decide(self.project, PIN)
        path.unlink()
        path.symlink_to(PROJECT.parent / path.name)
        with self.assertRaises(ValueError):
            plan.decide(self.project, PIN)


class Review(unittest.TestCase):
    def setUp(self):
        self.trials = receipts()
        self.snap = self.trials["snapshots"]
        self.first = self.snap["dub.ardour"]
        self.bundle = self.first["bundle"]

    def test_confirmed_pair_of_snapshots(self):
        with patch.object(subprocess, "Popen", side_effect=AssertionError("только чтение")):
            result = plan.decide(PROJECT, PIN, self.trials, transport="stopped")
        self.assertEqual(result["decision"], "recommend", result["problems"])
        self.assertEqual(result["recommended_paths"], [["Ess.so", "Comp.so"]])
        self.assertFalse(result["auto_grouping_allowed"])
        if SHOW:
            print("\nСИМУЛЯЦИЯ. Синтетические проверки контракта, реальных измерений нет.")
            plan.explain(result)

    def test_current_recording_overrides_approved_snapshot(self):
        for state in (None, "playing", "armed", "recording", "monitoring"):
            with self.subTest(state=state):
                result = plan.decide(PROJECT, PIN, self.trials, transport=state)
                self.assertEqual(result["decision"], "blocked")
                self.assertFalse(result["recommended_paths"])
                self.assertIn("Транспорт", result["problems"][0])

    def test_reject_proof_for_subset_or_other_project(self):
        with patch.dict(self.trials, project_sha256="b" * 64), self.assertRaises(ValueError):
            plan.decide(PROJECT, PIN, self.trials, transport="stopped")
        del self.snap["edit.ardour"]
        with self.assertRaises(ValueError):
            plan.decide(PROJECT, PIN, self.trials, transport="stopped")

    def test_replayed_snapshot(self):
        self.snap["edit.ardour"] = self.first
        self.assertFalse(plan.decide(PROJECT, PIN, self.trials, transport="stopped")["recommended_paths"])

    def test_no_shared_host_on_one_fault_or_missing_sidechain_check(self):
        graph, = self.bundle["project"]["graphs"].values()
        for item, field in ((self.first["safety"]["faults"]["13"], "recording_intact"),
                            (graph["checks"]["Ess.so"], "sidechain")):
            with patch.dict(item, {field: False}):
                self.assertFalse(plan.decide(PROJECT, PIN, self.trials, transport="stopped")["recommended_paths"])

    def test_rebound_receipt_cannot_hide_regression_or_simulation(self):
        evidence, = self.bundle["evidence"].values()
        runs = evidence["trials"]["runs"]
        for item, field, value in ((runs[1], "xruns", 1), (runs[1], "pss_peak_kib", 399999),
                                   (evidence["trials"], "source", "synthetic")):
            with patch.dict(item, {field: value}):
                helper.refresh(self.first)
                self.assertFalse(plan.decide(PROJECT, PIN, self.trials, transport="stopped")["recommended_paths"])

    def test_refuse_new_runtime_and_other_graph_after_repinning(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        project = shutil.copytree(PROJECT.parent, tmp / "demo") / "project.json"
        manifest = json.loads(project.read_bytes())
        for field in ("runtime", "prefix", "host"):
            value = {"runtime": "wine-" + "7"*64, "prefix": "/demo", "host": "0"*64}[field]
            with patch.dict(manifest["profile"], {field: value}):
                # If prefix changes keep the synthetic layout valid.
                updated = deepcopy(manifest)
                if field == "prefix":
                    for spec in updated["profile"]["modules"].values():
                        spec["target"] = spec["target"].replace("/demo/voice/", "/demo/")
                project.write_bytes(plan.h.canonical(updated))
                self.trials["project_sha256"] = sha(project)
                self.assertFalse(plan.decide(project, sha(project), self.trials, transport="stopped")["recommended_paths"])

    def test_opposite_orders_in_individually_valid_trials(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        project = shutil.copytree(PROJECT.parent, tmp / "demo") / "project.json"
        manifest = json.loads(project.read_bytes())
        xml = project.parent / "edit.ardour"
        tree = ET.parse(xml)
        route = tree.find(".//Route")
        p = route.find('Processor[@id="13"]')
        route.remove(p)
        route.insert(list(route).index(route.find('Processor[@id="12"]')), p)
        tree.write(xml, encoding="utf-8")
        manifest["snapshots"][xml.name] = sha(xml)
        project.write_bytes(plan.h.canonical(manifest))
        pin = sha(project)
        result = plan.decide(project, pin, receipts(project, pin), transport="stopped")
        self.assertTrue(all(x["decision"] == "review" for x in result["snapshots"].values()))
        self.assertIn("различается", result["problems"][0])
        self.assertFalse(result["recommended_paths"])

    def test_cli_no_writes_and_wrong_evidence_pin(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        project = shutil.copytree(PROJECT.parent, tmp / "demo") / "project.json"
        proof = project.parent / "fixture.json"
        proof.write_bytes(plan.h.canonical(self.trials))
        before = {p.name: sha(p) for p in project.parent.iterdir()}
        self.assertEqual(cli(project, PIN).returncode, 1)
        options = ["--evidence", str(proof), "--evidence-sha256"]
        self.assertEqual(cli(project, PIN, *options, "0"*64).returncode, 2)
        self.assertEqual(cli(project, PIN, *options, sha(proof)).returncode, 1)
        accepted = cli(project, PIN, *options, sha(proof), "--transport", "stopped")
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertEqual(json.loads(accepted.stdout)["recommended_paths"], [["Ess.so", "Comp.so"]])
        self.assertEqual(before, {p.name: sha(p) for p in project.parent.iterdir()})


class Probe(unittest.TestCase):
    def test_actual_probe_config_and_logs(self):
        if BOX is None:
            self.skipTest("Передайте --box для чтения архивов 47")
        with patch.object(subprocess, "Popen", side_effect=AssertionError("только чтение")):
            result = plan.strategy.reference(BOX)
        self.assertEqual(result["paced"]["decision"], "blocked")
        expected = [("03-isolated", "732435fc5b49802596620a0839510cf229495bdb556a04373a41290cbc9732ac",
                     "individually, 64-bit"),
                    ("04-shared", "28392f84263ef67cc8fc91e5edfcfa117d8566aad14cf1c68da15a1071838d97",
                     'plugin group "lab-gain-probe", 64-bit')]
        for stem, pin, mode in expected:
            log = plan.read(BOX / f"breakdown-01/{stem}.log", pin).decode()
            # Four original instances and four recreated from saved state.
            ids = re.findall(r"^.*?\[(Gain-[^]]+)\] Initializing yabridge version 5\.1\.1$", log, re.M)
            self.assertEqual(len(ids), 8)
            self.assertEqual(len(set(ids)), 8)
            for key, value in (("config from", '/probe/wrappers/yabridge.toml, section "Gain.so"'),
                               ("hosting mode", mode)):
                rows = re.findall(r"^.*?\[(Gain-[^]]+)\] " + key + r": +'([^'\n]*)'$", log, re.M)
                self.assertCountEqual(rows, [(ident, value) for ident in ids])
        modules = {"Gain.so": {}}
        plan.audit_rules(b'["Gain.so"]\n', modules)
        with self.assertRaisesRegex(ValueError, "уже объединяет"):
            plan.audit_rules(b'["Gain.so"]\ngroup = "lab-gain-probe"\n', modules)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--box", type=Path)
    parser.add_argument("--show-example", action="store_true")
    args, rest = parser.parse_known_args()
    BOX, SHOW = args.box, args.show_example
    unittest.main(argv=[sys.argv[0], *rest])
