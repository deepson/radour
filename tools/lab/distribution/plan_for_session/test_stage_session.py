# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a synthetic, non-running session profile with two independent scan roots."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
BASE = "115d32d692f995b6ac4457fec2fdfa799bfad12b"
SHOW = False


def setUpModule():
    global tool, lab, trial, vst
    folder = HERE.parent
    if not (folder / "profile_launch.py").is_file():
        temp = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(temp.cleanup)
        folder = Path(temp.name) / "distribution"
        folder.mkdir()
        # Pre-integration worktree lacks the runtime verifier and fixed group generator.
        for name in ("groups", "group_stage", "rt_compare", "profile_launch", "windows_vst",
                     "test_windows_vst", "test_profile_launch"):
            (folder / (name + ".py")).write_bytes(subprocess.check_output(
                ["git", "show", f"{BASE}:tools/lab/distribution/{name}.py"], cwd=HERE))
        for name in ("host_evidence", "group_strategy", "group_families", "group_readiness",
                     "test_group_strategy"):
            shutil.copyfile(HERE.parent / (name + ".py"), folder / (name + ".py"))
        (folder / HERE.name).mkdir()
        for name in ("stage_session", "plan", "session_graph"):
            shutil.copyfile(HERE / (name + ".py"), folder / HERE.name / (name + ".py"))
    paths = sys.path.copy()
    names = ("groups", "group_stage", "rt_compare", "profile_launch", "windows_vst",
             "test_windows_vst", "test_profile_launch", "host_evidence", "group_strategy",
             "group_families", "group_readiness", "test_group_strategy", "stage_session", "plan", "session_graph")
    saved = {k: sys.modules.pop(k) for k in names if k in sys.modules}

    def restore():
        for key in names:
            sys.modules.pop(key, None)
        sys.modules.update(saved)
        sys.path[:] = paths

    unittest.addModuleCleanup(restore)
    sys.path[:0] = [str(folder / HERE.name), str(folder)]
    import stage_session as tool
    import test_profile_launch as lab
    import test_group_strategy as trial
    trial.s, trial.h = tool.plan.strategy, tool.h
    vst = tool.stage.launch.vst


def controller(command, env, cwd):
    result = lab.controller(command, env, cwd)
    if command[1] == "sync":
        settings = tomllib.loads((cwd / "config/yabridgectl/config.toml").read_text())
        folder = cwd / "home/.vst/yabridge"
        for name in ("Voice/EQ", "Duck"):
            wrapper = folder / (name + ".so")
            lab.put(wrapper, (folder / "Keys.so").read_bytes())
            wrapper.with_suffix(".dll").symlink_to(Path(settings["plugin_dirs"][0]) / (name + ".dll"))
    return result


class SessionStage(unittest.TestCase):
    def setUp(self):
        self.lab = lab.LaunchTests()
        self.addCleanup(self.lab.doCleanups)
        self.lab.setUp()
        self.addCleanup(self.lab.tearDown)
        self.prefix = self.lab.base / "Prefix A"
        self.dest = self.lab.base / "stage-a"
        self.demo = shutil.copytree(HERE / "demo", self.lab.base / "Saved")
        self.project = self.demo / "project.json"
        self.evidence = self.demo / "proof.json"
        self.bind_profile()

    def bind_profile(self, wine=None):
        self.fx = self.prefix / "drive_c/FX"
        for name in ("Voice/EQ", "Duck"):
            lab.put(self.fx / (name + ".dll"), lab.pe() + name.encode())
        # The base fixture reuses identical bytes, deliberately disallowed by plan.py.
        (self.fx / "Pad.vst3").write_bytes(lab.pe() + b"Pad")
        with patch.object(vst, "run", side_effect=controller):
            self.source = self.lab.sync("Session" if not wine else "Proton stage", wine, self.prefix)
        self.origin = ["--root", self.lab.root, "--source", self.source, "--sha256",
                       vst.digest(self.source / "profile.json")]
        self.bench = self.demo / "bench.json"
        self.bench.write_bytes(b'{"synthetic":true,"kernel":"test","backend":"Dummy"}')
        self.conditions = ["--conditions", self.bench, "--conditions-sha256", vst.digest(self.bench)]
        self.info = self.cli(*self.conditions, "--describe")
        self.make_project()
        self.opts = [*self.conditions, "--project", self.project, "--confirm", vst.digest(self.project),
                     "--evidence", self.evidence, "--evidence-sha256", vst.digest(self.evidence),
                     "--snapshot", "edit.ardour", "--transport", "stopped", "--revision", self.dest.name]
        self.preview = self.cli(*self.opts)
        self.token = self.preview["approval"]

    def tearDown(self):
        self.lab.spawn.assert_not_called()

    def cli(self, *args, reject=False):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            try:
                status = tool.main(list(map(str, [*self.origin, *args])))
            except SystemExit as exc:
                if not reject:
                    self.fail(err.getvalue())
                self.assertEqual(exc.code, 2)
                self.assertFalse(out.getvalue())
                return err.getvalue()
        self.assertFalse(reject, out.getvalue())
        self.assertEqual(status, 0)
        return json.loads(out.getvalue())

    def stage(self, **changes):
        args = [*self.opts, "--stage", "--accept-shared-failure", self.token]
        for key, value in changes.items():
            args[args.index("--" + key.replace("_", "-")) + 1] = value
        return self.cli(*args, reject=bool(changes))

    def make_project(self):
        data = json.loads((HERE / "demo/project.json").read_bytes())
        p = data["profile"]
        inv = self.info["inventory"]
        p.update(source_pin=self.info["source_pin"], host=inv["host"], prefix=str(self.prefix),
                 runtime=inv["plugins"]["Keys.so"]["runtime"], environment_sha256=self.info["environment_sha256"])
        uid = "ABCD" * 8
        modules = p["modules"]
        modules["Keys.so"] = modules.pop("Ess.so")
        modules["Pad.vst3"] = modules.pop("Comp.so")
        for path, spec in modules.items():
            target = self.fx / (path.replace(".so", ".dll"))
            spec.update(target=str(target), sha256=vst.digest(target))
        data["registry"] = {"Keys.so": "1001", "Pad.vst3": uid, "Voice/EQ.so": "1000", "Duck.so": "1003"}
        for name in data["snapshots"]:
            xml = self.demo / name
            xml.write_text(xml.read_text().replace('type="lxvst" name="Comp" unique-id="1002"',
                                                   f'type="vst3" name="Comp" unique-id="{uid}"'))
            data["snapshots"][name] = vst.digest(xml)
        for fmt, raw in (("vst2", '["Keys.so"]\n["Voice/EQ.so"]\n["Duck.so"]\n'),
                         ("vst3", '["Pad.vst3"]\nframe_rate = 60\n')):
            config = self.demo / (fmt + ".yabridge.toml")
            config.write_text(raw)
            data["configs"][fmt] = vst.digest(config)
        self.project.write_bytes(tool.h.canonical(data))
        pin = vst.digest(self.project)
        inputs, _, _ = tool.plan.extract(self.project, pin)
        proof = dict(project_sha256=pin, snapshots={})
        for name, scenario in inputs.items():
            trial.fixture(scenario)  # temporary measured-interface stub, never release evidence
            record = scenario["profiles"][0]
            proof["snapshots"][name] = {key: record[key] for key in ("bundle", "safety")}
        self.evidence.write_bytes(tool.h.canonical(proof))

    def test_synthetic_round_trip(self):
        before = lab.snapshot(self.lab.base)
        self.assertEqual(self.cli(*self.opts, "--preview"), self.preview)
        self.assertEqual(before, lab.snapshot(self.lab.base))
        self.assertNotIn("receipt", self.preview)
        self.assertEqual(self.preview["groups"], [["Keys.so", "Pad.vst3"]])
        staged = self.stage()
        self.assertFalse(staged["activated"])
        verified = self.cli(*self.opts, "--verify", staged["receipt"])
        self.assertEqual(verified["action"], "verified")
        self.assertEqual(verified["profile_sha256"], vst.digest(self.dest / "profile.json"))
        self.assertNotEqual(staged["receipt"], self.token)
        self.assertEqual(self.info["environment"]["runtime_files_sha256"],
                         json.loads((self.dest / "profile.json").read_bytes())["runtime_files_sha256"])
        after = lab.snapshot(self.lab.base)
        self.assertTrue(all(after[k] == v for k, v in before.items()))
        rules = {}
        for path, content in self.preview["rules"].items():
            self.assertEqual((self.dest / path).read_text(), content)
            rules.update(tomllib.loads(content))
        self.assertEqual(len(self.preview["rules"]), 2)
        self.assertTrue(rules["Keys.so"]["group"])
        self.assertEqual(rules["Keys.so"]["group"], rules["Pad.vst3"]["group"])
        self.assertEqual(rules["Pad.vst3"]["frame_rate"], 60)
        self.assertEqual(rules["Voice/EQ.so"], {})
        self.assertEqual(rules["Duck.so"], {})
        with self.assertRaisesRegex(ValueError, "группиров"):
            tool.stage.launch.plan(self.lab.root, [self.dest])
        self.assertEqual(self.cli("--rollback", self.info["source_pin"])["action"], "select_original")
        if SHOW:
            print("СИНТЕТИКА. Временная ревизия создана и проверена. Запуска нет.")
            for path, content in self.preview["rules"].items():
                print(path, content, sep="\n")
            print("Возврат к исходной ревизии проверен. Временное дерево будет удалено.")

    def test_changed_during_verification(self):
        staged = self.stage()
        evaluate = tool.evaluate
        calls = 0

        def swapped(args):
            nonlocal calls
            calls += 1
            if calls == 2:
                (self.dest / "cache/foreign").write_text("changed")
            return evaluate(args)

        with patch.object(tool, "evaluate", side_effect=swapped):
            self.cli(*self.opts, "--verify", staged["receipt"], reject=True)
        self.assertEqual(calls, 2)

    def test_explicit_decision_only(self):
        for options in (["--stage"], ["--accept-shared-failure", self.token], ["--verify", self.token],
                        ["--stage", "--accept-shared-failure", "0"*64], ["--stage", "--preview"]):
            self.cli(*self.opts, *options, reject=True)
        for change in (dict(snapshot="dub.ardour"), dict(revision="stage-b"), dict(transport="recording"),
                       dict(revision="../other"), dict(snapshot="missing"), dict(conditions_sha256="b"*64)):
            self.stage(**change)
        self.assertFalse(self.dest.exists())
        self.assertFalse(self.dest.with_name("stage-b").exists())

    def test_refuse_replacement_and_foreign_receipt(self):
        self.stage()
        before = lab.snapshot(self.dest)
        self.cli(*self.opts, "--stage", "--accept-shared-failure", self.token, reject=True)
        for token in (self.token, "f"*64):
            self.cli(*self.opts, "--verify", token, reject=True)
        self.assertEqual(lab.snapshot(self.dest), before)

    def test_snapshot_and_other_receipts_are_bound(self):
        for path in (self.demo / "dub.ardour", self.demo / "edit.ardour", self.demo / "vst2.yabridge.toml",
                     self.project, self.evidence, self.bench):
            original = path.read_bytes()
            path.write_bytes(original + b"\n")
            self.cli(*self.opts, "--stage", "--accept-shared-failure", self.token, reject=True)
            path.write_bytes(original)
        self.evidence.write_bytes(self.evidence.read_bytes() + b"\n")
        self.stage(evidence_sha256=vst.digest(self.evidence))
        self.assertFalse(self.dest.exists())

    def test_unselected_trial_and_untrusted_decision(self):
        evidence = json.loads(self.evidence.read_bytes())
        other = evidence["snapshots"]["dub.ardour"]
        other["safety"]["faults"]["12"]["no_stall"] = False
        for bad in (evidence, self.preview, {"decision": "recommend", "approved": True}):
            self.evidence.write_bytes(tool.h.canonical(bad))
            self.stage(evidence_sha256=vst.digest(self.evidence))
        self.assertFalse(self.dest.exists())

    def test_changed_versions_before_preview(self):
        for path in (self.lab.host, self.lab.wine, self.lab.wine.with_name("wineserver"),
                     self.lab.bridge / "yabridge-host.exe.so", self.fx / "Keys.dll", self.fx / "Pad.vst3",
                     self.prefix / "system.reg", self.source / "profile.json",
                     self.source / "home/.vst/yabridge/Keys.so"):
            with self.subTest(path=path):
                data = path.read_bytes()
                path.write_bytes(data + b"update")
                self.cli(*self.opts, reject=True)
                path.write_bytes(data)
        self.assertFalse(self.dest.exists())

    def test_versioned_studio_without_standalone_host(self):
        self.lab.host.unlink()
        self.cli(*self.conditions, "--describe", reject=True)
        folder = self.lab.host.parent
        binary = folder / "ardour-9.8.10"
        engine = folder / "libardour.so.3.0.0"
        for path in (binary, engine):
            lab.put(path, self.lab.elf, True)
        (folder / "libardour.so.3").symlink_to(engine.name)
        lab.put(self.lab.root / "start.sh", b"fixture")
        (self.lab.root / "bin").mkdir()
        (self.lab.root / "bin/ardour9").symlink_to("../start.sh")
        self.info = self.cli(*self.conditions, "--describe")
        self.cli(*self.opts, reject=True)  # old trials for the removed host
        self.make_project()
        for key, path in (("--confirm", self.project), ("--evidence-sha256", self.evidence)):
            self.opts[self.opts.index(key) + 1] = vst.digest(path)
        refreshed = self.cli(*self.opts)
        self.assertFalse(refreshed["standalone_host_present"])
        self.assertFalse(refreshed["launch_authorized"])
        binary.rename(folder / "ardour-9.8.11")
        self.cli(*self.opts, reject=True)
        (folder / "ardour-9.8.11").rename(binary)
        engine.write_bytes(engine.read_bytes() + b"changed")
        self.cli(*self.opts, reject=True)
        self.assertFalse(self.dest.exists())

    def test_verification_rechecks_source_and_authorization_scope(self):
        staged = self.stage()
        for path in (self.lab.host, self.fx / "Duck.dll", self.demo / "dub.ardour", self.bench):
            with self.subTest(path=path):
                data = path.read_bytes()
                path.write_bytes(data + b"update")
                self.cli(*self.opts, "--verify", staged["receipt"], reject=True)
                path.write_bytes(data)
        moved = list(self.opts)
        moved[moved.index("--snapshot") + 1] = "dub.ardour"
        self.cli(*moved, "--verify", staged["receipt"], reject=True)
        self.assertEqual(self.cli(*self.opts, "--verify", staged["receipt"])["action"], "verified")

    def test_proton_version_and_runtime_after_publication(self):
        self.lab.sync("Proton", self.lab.proton)
        self.prefix = self.lab.base / "compatdata/1/pfx"
        self.bind_profile(self.lab.proton)
        receipt = self.stage()["receipt"]
        for path in (self.prefix.parent / "version", self.lab.proton,
                     self.lab.proton.parent / "files/lib64/wine/x86_64-unix/ntdll.so"):
            old = path.read_bytes()
            path.write_bytes(old + b"changed")
            self.cli(*self.opts, "--verify", receipt, reject=True)
            path.write_bytes(old)
        self.assertEqual(self.cli(*self.opts, "--verify", receipt)["action"], "verified")

    def test_inherited_group_and_incomplete_conditions(self):
        inherited = self.source.parent / "yabridge.toml"
        inherited.write_text('["*"]\ngroup="shared"\n')
        self.cli(*self.opts, "--stage", "--accept-shared-failure", self.token, reject=True)
        inherited.unlink()
        self.bench.write_text("{}")
        self.cli("--describe", "--conditions", self.bench, "--conditions-sha256",
                 vst.digest(self.bench), reject=True)
        self.assertFalse(self.dest.exists())

    def test_environment_changed_after_measurement(self):
        with patch.object(tool, "environment", side_effect=lambda *a: {"schema": 2}):
            self.assertIn("изменились", self.cli(*self.opts, reject=True))
        lab.put(self.lab.root / "share/dawlab/runtime.json", b'{"revision":2}')
        self.cli(*self.opts, reject=True)

    def test_tampering_and_rollback_without_evidence(self):
        staged = self.stage()
        path = self.dest / "home/.vst/yabridge/yabridge.toml"
        path.write_text('["Keys.so"]\ngroup=""\n')
        self.cli(*self.opts, "--verify", staged["receipt"], reject=True)
        self.evidence.unlink()
        self.project.unlink()
        before = lab.snapshot(self.lab.base)
        restored = self.cli("--rollback", self.info["source_pin"])
        self.assertEqual(restored["source"], str(self.source))
        self.assertFalse(restored["activated"])
        self.cli("--rollback", "f"*64, reject=True)
        self.assertEqual(before, lab.snapshot(self.lab.base))

    def test_race_during_publication_never_issues_receipt(self):
        publish = tool.stage.publish

        def changed(*args):
            publish(*args)
            self.evidence.write_bytes(b"{}")

        with patch.object(tool.stage, "publish", side_effect=changed):
            self.cli(*self.opts, "--stage", "--accept-shared-failure", self.token, reject=True)
        self.assertTrue(self.dest.is_dir())
        self.assertEqual(self.cli("--rollback", self.info["source_pin"])["action"], "select_original")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--demo", action="store_true")
    args, rest = parser.parse_known_args()
    SHOW = args.demo
    unittest.main(argv=[sys.argv[0], *rest])
