# SPDX-License-Identifier: GPL-3.0-or-later
"""Only synthetic windows_vst fixtures. VST/Wine/controller execution is forbidden."""
from argparse import Namespace
from contextlib import ExitStack, redirect_stderr
from copy import deepcopy
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
BASE = "d3eb2ae9cfec1a36aa88e526fbf590a1dd1537de"


def setUpModule():
    global stage, fixture, he
    folder = HERE
    if not (HERE / "profile_launch.py").is_file():
        # This lane predates integration. Use only a fixed local Git snapshot in
        # disposable storage. The production tool does not read Git or run helpers.
        directory = tempfile.TemporaryDirectory()
        unittest.addModuleCleanup(directory.cleanup)
        folder = Path(directory.name)
        for name in ("groups.py", "rt_compare.py", "profile_launch.py", "windows_vst.py",
                     "test_windows_vst.py", "test_profile_launch.py"):
            (folder / name).write_bytes(subprocess.check_output(
                ["git", "show", f"{BASE}:tools/lab/distribution/{name}"], cwd=HERE))
        for name in ("group_stage.py", "host_evidence.py"):
            shutil.copyfile(HERE / name, folder / name)
        # Discovery may have already imported this lane's older groups.py.
        # Keep the isolated fixture from changing other tests' imports.
        names = {file.stem for file in folder.glob("*.py")}
        cached = {name: sys.modules.pop(name) for name in names if name in sys.modules}

        def restore():
            for name in names:
                sys.modules.pop(name, None)
            sys.modules.update(cached)

        unittest.addModuleCleanup(restore)
    sys.path.insert(0, str(folder))
    unittest.addModuleCleanup(sys.path.remove, str(folder))
    import group_stage as stage
    import test_profile_launch as fixture
    he = stage.he


def synthetic(inventory):
    # Exercise eligibility using a fabricated in-memory measurement contract.
    inventory = deepcopy(inventory)
    keys = sorted(k for k, spec in inventory["plugins"].items() if spec.get("mode") != "isolated")
    inventory["chains"]["voice"] = dict(members=keys, block=128, rate=48000, compatible=True)
    inventory["plugins"][keys[0]]["options"] = dict(hide_daw=True)
    graph = dict(graph_sha256="7" * 64, features=[],
                 checks={k: dict.fromkeys(he.BASE, True) for k in keys},
                 pairs=dict(open=[1, 2, 3, 4, 5], closed=[6, 7, 8, 9, 10]))
    project = dict(schema_version=1, inventory=inventory, environment_sha256="8" * 64,
                   graphs=dict(voice=graph))
    manifest = he.manifests(project)["voice"]
    trials = he.rt_compare.example()
    trials["source"] = "measured"
    for profile in trials["profiles"].values():
        profile["runtime"] = inventory["plugins"][keys[0]]["runtime"]
    for run in trials["runs"]:
        run["conditions"].update(manifest_sha256=manifest, instances=len(keys))
    resources = [dict(pair=r["pair"], side=r["side"], run_sha256=he.digest(r),
                      cpu_us=100 if r["side"] == "A" else 85, rss_kib=1000) for r in trials["runs"]]
    result = dict(project=project, evidence=dict(voice=dict(trials=trials, resources=resources,
                                                           report=he.rt_compare.compare(trials))))
    result["toml"] = he.evaluate(result)[1].toml
    return result


class StageTests(unittest.TestCase):
    def setUp(self):
        # The upstream fixture exercises real sync metadata with a fake controller,
        # dummy ELF/PE headers and a guard that raises on every Popen.
        self.lab = fixture.LaunchTests()
        self.addCleanup(self.lab.doCleanups)
        self.lab.setUp()
        self.addCleanup(self.lab.tearDown)
        self.source = self.lab.first
        self.root = self.lab.root
        self.dest = self.source.parent / "stage-02"
        self.prefix = self.lab.base / "Prefix A"
        self.pe = self.prefix / "drive_c/FX/Keys.dll"
        self.wrapper = self.source / "home/.vst/yabridge/Keys.so"
        self.link = self.wrapper.with_suffix(".dll")
        self.base = dict(source=self.source, root=self.root, sha256=stage.launch.vst.digest(
            self.source / "profile.json"), revision=self.dest.name, review=False, stage=False,
                         verify=None, rollback=None, accept_shared_failure=None)
        self.original = self.call()
        self.bundle = synthetic(self.original["inventory"])
        self.preview = self.call(review=True)
        self.token = self.preview["approval"]

    def tearDown(self):
        self.lab.spawn.assert_not_called()

    def call(self, **overrides):
        return stage.process(Namespace(**{**self.base, **overrides}), getattr(self, "bundle", None))

    def apply(self, **changes):
        return self.call(**dict({"stage": True, "accept_shared_failure": self.token}, **changes))

    def refuse(self, **changes):
        with self.assertRaises((ValueError, stage.launch.vst.Problem, OSError)):
            self.apply(**changes)

    def test_isolated_default_and_new_revision(self):
        before = fixture.snapshot(self.lab.base)
        self.assertEqual(self.call()["evidence"], "none")
        self.assertFalse(self.original["activated"])
        self.assertEqual(self.preview["affected"], {"voice": ["Keys.so", "Pad.vst3"]})
        self.assertEqual(self.preview, self.call(review=True))
        self.assertEqual(fixture.snapshot(self.lab.base), before)
        result = self.apply()
        self.assertEqual(result["action"], "staged")
        self.assertEqual(result["sha256"], self.call(verify=self.token)["sha256"])
        self.assertFalse(result["activated"])
        after = fixture.snapshot(self.lab.base)
        for path, state in before.items():
            self.assertEqual(after[path], state)
        for kind, plugin in (("vst2", "Keys.so"), ("vst3", "Pad.vst3")):
            path = self.dest / stage.SCAN[kind] / "yabridge.toml"
            rules = tomllib.loads(path.read_text())
            self.assertEqual(list(rules), [plugin])
            self.assertEqual(rules[plugin]["group"], self.preview["decision"]["groups"]["voice"])
            if kind == "vst2":
                self.assertIs(rules[plugin]["hide_daw"], True)
        profile = json.loads((self.dest / "profile.json").read_bytes())
        self.assertEqual(profile["XDG_CONFIG_HOME"], str(self.dest / "config"))
        self.assertEqual(profile["group_stage"]["approval"], self.token)
        self.assertFalse((self.dest / "config/yabridgectl/config.toml").exists())
        self.assertFalse((self.dest / "home/.vst/yabridge/Keys.so").samefile(self.wrapper))
        # The isolated launcher must still refuse this new profile specifically for grouping.
        with self.assertRaisesRegex(ValueError, "группиров"):
            stage.launch.plan(self.root, [self.dest])

    def test_rollback_never_mutates_or_depends_on_new_files(self):
        self.apply()
        (self.dest / "cache/changed").write_text("extra")
        with self.assertRaises(ValueError):
            self.call(verify=self.token)
        before = fixture.snapshot(self.lab.base)
        result = self.call(rollback=self.original["source_pin"])
        self.assertEqual(result["action"], "select_original")
        self.assertEqual(result["source"], str(self.source))
        self.assertEqual(fixture.snapshot(self.lab.base), before)
        with self.assertRaises(ValueError):
            self.call(rollback="0" * 64)

    def test_explicit_decision_cannot_move_or_overwrite(self):
        for changes in (dict(accept_shared_failure=None), dict(accept_shared_failure="1" * 64),
                        dict(revision="stage-03"), dict(revision="../stage-02"),
                        dict(revision="cache"), dict(revision="/tmp/stage-02"),
                        dict(sha256="b" * 64), dict(root=self.lab.base)):
            with self.subTest(changes=changes):
                self.refuse(**changes)
        self.assertFalse(self.dest.exists())
        self.apply()
        before = fixture.snapshot(self.dest)
        self.refuse()
        self.assertEqual(before, fixture.snapshot(self.dest))

    def test_no_evidence_or_invalid_measurement(self):
        valid = self.bundle
        self.bundle = None
        self.refuse()
        self.bundle = deepcopy(valid)
        self.bundle["evidence"]["voice"]["trials"]["source"] = "synthetic"
        self.refuse()
        self.bundle = deepcopy(valid)
        self.bundle["project"]["inventory"]["plugins"]["Keys.so"]["mode"] = "isolated"
        self.refuse()
        self.bundle = deepcopy(valid)
        self.bundle["toml"] = self.bundle["toml"].replace(self.preview["decision"]["groups"]["voice"], "")
        with self.assertRaisesRegex(ValueError, "dangerous empty"):
            self.call(review=True)
        self.assertFalse(self.dest.exists())

    def test_complete_but_unrelated_evidence(self):
        for key, value in (("prefix", "other"), ("runtime", "wine-other"),
                           ("build", "other"), ("bitness", 32)):
            inv = deepcopy(self.original["inventory"])
            for spec in inv["plugins"].values():
                spec[key] = value
            self.bundle = synthetic(inv)
            with self.assertRaisesRegex(ValueError, "unbound"):
                self.call(review=True)
        self.assertFalse(self.dest.exists())

    def test_changed_binary_hashes_before_and_after_staging(self):
        for path in (self.pe, self.lab.wine, self.lab.wine.with_name("wineserver"),
                     self.lab.bridge / "yabridge-host.exe.so", self.wrapper):
            saved = path.read_bytes()
            path.write_bytes(saved + b"changed")
            self.refuse()
            path.write_bytes(saved)
        self.assertFalse(self.dest.exists())
        self.apply()
        self.pe.write_bytes(self.pe.read_bytes() + b"changed")
        with self.assertRaises(ValueError):
            self.call(verify=self.token)
        with self.assertRaises(ValueError):
            self.call(rollback=self.original["source_pin"])

    def test_changed_source_json_blocked_even_if_ignorable(self):
        path = self.source / "profile.json"
        path.write_text(path.read_text() + " ")
        self.refuse()
        self.refuse(sha256=stage.launch.vst.digest(path))
        self.assertFalse(self.dest.exists())

    def test_symlinks_hardlinks_and_undeclared_entries(self):
        alias = self.lab.base / "alias"
        alias.symlink_to(self.pe)
        for target in (alias, self.pe.parent / "Pad.vst3", self.lab.base / "dangling"):
            self.link.unlink()
            self.link.symlink_to(target)
            self.refuse()
        self.link.unlink()
        self.link.symlink_to(self.pe)
        extra = self.wrapper.with_name("hidden.dll")
        extra.symlink_to(self.pe)
        self.refuse()
        extra.unlink()
        extra.hardlink_to(self.pe)
        self.refuse()
        extra.unlink()
        self.dest.symlink_to(self.source)
        self.refuse()
        self.assertEqual(self.dest.readlink(), self.source)

    def test_untrusted_or_busy_input(self):
        self.source.chmod(0o755)
        self.refuse()
        self.source.chmod(0o700)
        with ExitStack() as stack:
            stage.launch.lock(stack, self.prefix)
            self.refuse()
        (self.source / "yabridge.toml").write_text('["*"]\ngroup = ""\n')
        self.refuse()
        self.assertFalse(self.dest.exists())

    def test_interrupted_publish_and_collision(self):
        real = stage.inspect
        for collision in (False, True):
            calls = 0

            def concurrent(*args):
                nonlocal calls
                calls += 1
                if calls == 2:
                    if collision:
                        self.dest.mkdir()
                    else:
                        raise ValueError("interrupted check")
                return real(*args)

            with patch.object(stage, "inspect", side_effect=concurrent):
                self.refuse()
            self.assertEqual(calls, 2)
            self.assertEqual(self.dest.exists(), collision)
            self.assertFalse(list(self.lab.base.glob(".group-stage-*")))
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_verify_rejects_retargeting_and_extra_toml(self):
        self.apply()
        link = self.dest / self.link.relative_to(self.source)
        link.unlink()
        link.symlink_to(self.pe.parent / "Pad.vst3")
        with self.assertRaises(ValueError):
            self.call(verify=self.token)
        link.unlink()
        link.symlink_to(self.pe)
        (self.dest / "home/yabridge.toml").write_text('["*"]\ngroup = ""\n')
        with self.assertRaises(ValueError):
            self.call(verify=self.token)

    def test_independent_plugin_has_no_group_key(self):
        target = self.pe.with_name("Solo.dll")
        target.write_bytes(self.pe.read_bytes())
        self.wrapper.with_name("Solo.so").write_bytes(self.wrapper.read_bytes())
        self.wrapper.with_name("Solo.dll").symlink_to(target)
        path = self.source / "profile.json"
        info = json.loads(path.read_bytes())
        info["targets"].append(str(target))
        info["plugins"] += 1
        path.write_bytes(he.canonical(info))
        self.base["sha256"] = stage.launch.vst.digest(path)
        inv = self.call()["inventory"]
        inv["plugins"]["Solo.so"]["mode"] = "isolated"
        self.bundle = synthetic(inv)
        self.token = self.call(review=True)["approval"]
        self.apply()
        toml = self.dest / stage.SCAN["vst2"] / "yabridge.toml"
        self.assertEqual(tomllib.loads(toml.read_text())["Solo.so"], {})
        toml.write_text(toml.read_text().replace('["Solo.so"]', '["Solo.so"]\ngroup = ""'))
        with self.assertRaises(ValueError):
            self.call(verify=self.token)

    def test_no_nested_profile_or_privilege_drift(self):
        other = self.source.parent / "profile.json"
        other.write_text("{}")
        self.refuse()
        other.unlink()
        self.apply()
        (self.dest / "profile.json").chmod(0o644)
        with self.assertRaises(ValueError):
            self.call(verify=self.token)

    def test_vst3_bundle_link_and_format(self):
        root = self.pe.parent
        target = root / "Pad.vst3/Contents/x86_64-win/Pad.vst3"
        self.assertEqual(stage.route(target, [root])[1:], (
            Path("Pad.vst3"), Path("Pad.vst3/Contents/x86_64-linux/Pad.so"),
            Path("Pad.vst3/Contents/x86_64-win/Pad.vst3")))
        with self.assertRaises(ValueError):
            stage.route(target.with_name("Other.vst3"), [root])

    def test_marker_change_invalidates_prior_review(self):
        marker = self.prefix / stage.launch.vst.MARKER
        marker.write_bytes(he.canonical(dict(prefix=str(self.prefix), wine=str(self.lab.wine), dlls={})))
        self.refuse()
        self.assertNotEqual(self.call()["source_pin"], self.original["source_pin"])
        self.assertFalse(self.dest.exists())

    def test_grouped_revision_cannot_be_recycled_as_sync_source(self):
        self.apply()
        for folder in stage.SCAN.values():
            (self.dest / folder / "yabridge.toml").unlink()
        with self.assertRaisesRegex(ValueError, "original isolated"):
            self.call(source=self.dest, sha256=stage.launch.vst.digest(self.dest / "profile.json"))

    def test_existing_proton_profile_is_staged_without_running(self):
        source = self.lab.sync("Proton", self.lab.proton)
        self.base.update(source=source, sha256=stage.launch.vst.digest(source / "profile.json"))
        self.bundle = synthetic(self.call()["inventory"])
        self.token = self.call(review=True)["approval"]
        self.apply()
        self.assertEqual(self.call(verify=self.token)["action"], "verified")

    def test_cli_review_stage_verify(self):
        def cli(*options):
            args = ["--root", str(self.root), "--source", str(self.source), "--sha256",
                    self.base["sha256"], "--revision", self.dest.name, *options]
            with patch.object(sys, "stdin") as stdin, patch.object(sys, "stdout") as stdout:
                stdin.buffer = io.BytesIO(he.canonical(self.bundle))
                stdout.buffer = io.BytesIO()
                self.assertEqual(stage.main(args), 0)
                return json.loads(stdout.buffer.getvalue())

        self.assertEqual(cli("--review")["approval"], self.token)
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            cli("--stage")
        self.assertFalse(self.dest.exists())
        cli("--stage", "--accept-shared-failure", self.token)
        self.assertEqual(cli("--verify", self.token)["action"], "verified")


if __name__ == "__main__":
    unittest.main()
