# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic inventories only. No plugin discovery or live yabridge configuration."""
from copy import deepcopy
from fnmatch import fnmatchcase
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest

if __package__:
    from . import groups
else:
    import groups


A = 'Озвучка/Голос "А".vst3'
B = "Набор #1/O'Brien.clap"
C = "FX/Голос.so"


def plugin(**changes):
    return dict({"runtime": "wine-10", "bitness": 64, "prefix": "lab-A", "build": "rev-7"}, **changes)


def chain(*paths, **changes):
    return dict({"members": list(paths), "compatible": True, "block": 256, "rate": 48000}, **changes)


def inventory(*paths):
    paths = paths or (A, B)
    return dict(version=1, root_id="synthetic", host="DAW Lab build A",
                plugins={p: plugin() for p in paths}, chains={"dialog": chain(*paths)})


def runs():
    return [dict(isolated=dict(cpu_us=100 + i, rss_kib=1000, p99_us=150, xruns=0),
                 shared=dict(cpu_us=100 + i, rss_kib=950, p99_us=150, xruns=0)) for i in range(3)]


def measure(data):
    for name, digest in groups.plan(data).signatures.items():
        data["chains"][name]["evidence"] = dict(signature=digest, runs=runs())
    return data


def parsed(data):
    return tomllib.loads(groups.plan(data).toml)


class GroupTests(unittest.TestCase):
    def test_exact_unicode_paths_toml_and_options(self):
        data = inventory()
        data["plugins"][A]["options"] = dict(editor_disable_host_scaling=True, frame_rate=60)
        data["plugins"][B]["options"] = dict(hide_daw=True, disable_pipes=False)
        out = parsed(measure(data))
        self.assertEqual(set(out), {A, B})
        self.assertEqual(out[A]["group"], out[B]["group"])
        self.assertRegex(out[A]["group"], r"^dawlab-[0-9a-f]{24}$")
        for path in out:
            self.assertEqual({k: v for k, v in out[path].items() if k != "group"}, data["plugins"][path]["options"])
        self.assertNotIn("lab-A", groups.plan(data).toml)

    def test_same_basename_different_chains_stable_across_table_order(self):
        paths = ["A/Voice.so", "A/Mix.so", "B/Voice.so", "B/Mix.so"]
        data = inventory(*paths)
        data["chains"] = {"one": chain(*paths[:2]), "two": chain(*paths[2:])}
        data["plugins"][paths[2]]["runtime"] = data["plugins"][paths[3]]["runtime"] = "proton-9"
        out = parsed(measure(data))
        names = [out[p]["group"] for p in paths]
        self.assertTrue(all(names))
        self.assertEqual(names[0], names[1])
        self.assertEqual(names[2], names[3])
        self.assertNotEqual(names[0], names[2])
        expected = groups.plan(data)
        for key in ("plugins", "chains"):
            data[key] = dict(reversed(data[key].items()))
        self.assertEqual(groups.plan(data), expected)

    def test_globs_traversal_aliases_and_nested_modules_rejected(self):
        for bad in ["", "/tmp/E.so", "./E.so", "C:/foo.so", "x/../E.so", "x//E.so", "x/./E.so",
                    r"win\e.so", "A.vst3/Contents/x86_64-linux/A.so", "dir.so/A.so",
                    "a.clap/x.so", "E.dll", "x\nE.so", "\u202eE.so", "E\x00.so", "a" * 253 + ".so",
                    "*", "**/a.so", "?.clap", "@(x|y).so", "x[a].so", "{a,b}.so", "x].so", 'x"]\n["y.so']:
            with self.subTest(path=bad), self.assertRaises(ValueError):
                groups.plan(inventory(bad, B))
        for paths in [("A.so", "a.so"), ("É.so", "E\u0301.so")]:
            with self.assertRaises(ValueError):
                groups.plan(inventory(*paths))

    def test_unknown_options_and_invalid_declarations(self):
        for changes in [dict(mode="share"), dict(bitness=16), dict(runtime=""), dict(prefix=False),
                        dict(conflicts=["missing.so"]), dict(options={"group": "global"}),
                        dict(options={"disable_pipes": "/tmp/foo"}), dict(options={"hide_daw": 1}),
                        dict(options={"frame_rate": True}), dict(options={"frame_rate": 241}),
                        dict(options={"vst3_prefer_32bit": True}), dict(buld="typo")]:
            data = inventory()
            data["plugins"][A].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                groups.plan(data)
        data = inventory(C, B)
        data["plugins"][C]["options"] = {"editor_disable_host_scaling": True}
        with self.assertRaises(ValueError):
            groups.plan(data)

    def test_host_requirements_and_explicit_veto_beat_even_profitable_runs(self):
        for change, reason in [
            (dict(runtime="proton-9"), "incompatible-hosts"), (dict(prefix="other"), "incompatible-hosts"),
            (dict(bitness=32), "incompatible-hosts"), (dict(mode="isolated"), "manual-isolation"),
            (dict(options={"frame_rate": 30}), "different-frame-rates"), (dict(conflicts=[B]), "conflict")
        ]:
            data = inventory()
            data["plugins"][A].update(change)
            measure(data)
            self.assertEqual(groups.plan(data).reasons["dialog"], reason)
            self.assertTrue(all("group" not in p for p in parsed(data).values()))
            data["chains"]["dialog"]["mode"] = "shared"
            self.assertEqual(groups.plan(data).blocked, ("dialog",))
        data = inventory()
        data["chains"]["dialog"]["compatible"] = False
        self.assertEqual(groups.plan(measure(data)).reasons["dialog"], "conflict")

    def test_repeated_instances_and_caps(self):
        for path in (A, B):
            data = measure(inventory(path, path))
            self.assertEqual(groups.plan(data).reasons["dialog"], "single-process")
            self.assertNotIn("group", parsed(data)[path])
        self.assertTrue(parsed(measure(inventory(C, C)))[C]["group"])
        data = measure(inventory(A, A, B, B))
        self.assertEqual(len(parsed(data)), 2)
        self.assertTrue(parsed(data)[A]["group"])
        data["max_instances"] = 3
        self.assertEqual(groups.plan(data).reasons["dialog"], "instance-limit")
        for invalid in [True, 1, 17]:
            data["max_instances"] = invalid
            with self.assertRaises(ValueError):
                groups.plan(data)

    def test_plugin_in_two_workloads_cannot_receive_two_policies(self):
        data = inventory()
        data["plugins"][C] = plugin()
        data["chains"]["music"] = chain(B, C)
        result = groups.plan(measure(data))
        self.assertEqual(set(result.reasons.values()), {"multiple-workloads"})
        self.assertTrue(all("group" not in p for p in parsed(data).values()))
        data["chains"]["music"]["mode"] = "isolated"
        self.assertTrue(all("group" not in p for p in parsed(data).values()))

    def test_signature_binds_measurements_to_deployment_and_workload(self):
        original = measure(inventory())
        for change in [
            lambda d: d.update(root_id="other"), lambda d: d.update(host="new build"),
            lambda d: d["chains"]["dialog"].update(rate=44100), lambda d: d["chains"]["dialog"].update(block=512),
            lambda d: d["chains"]["dialog"]["members"].reverse(),
            lambda d: d["chains"]["dialog"]["members"].append(A),
            lambda d: d["plugins"][A].update(build="revision B"),
            lambda d: d["plugins"][B].update(options={"hide_daw": True}),
            lambda d: d["chains"].update(alt=d["chains"].pop("dialog")),
        ]:
            data = deepcopy(original)
            change(data)
            result = groups.plan(data)
            self.assertEqual(list(result.reasons.values()), ["stale"])
            self.assertTrue(result.blocked)
            self.assertNotIn("group", parsed(data)[A])

    def test_savings_must_be_consistent_and_without_tradeoffs(self):
        for change in [dict(xruns=1), dict(p99_us=151), dict(cpu_us=101), dict(rss_kib=951),
                       dict(cpu_us=80, rss_kib=1001), dict(cpu_us=80, rss_kib=1000)]:
            data = measure(inventory())
            data["chains"]["dialog"]["evidence"]["runs"][0]["shared"].update(change)
            self.assertNotIn("group", parsed(data)[A])
        data = measure(inventory())
        for row in data["chains"]["dialog"]["evidence"]["runs"]:
            row["shared"].update(cpu_us=90, rss_kib=1000)
        data["chains"]["dialog"]["mode"] = "shared"
        self.assertTrue(parsed(data)[A]["group"])
        self.assertFalse(groups.plan(data).blocked)
        data["chains"]["dialog"]["evidence"]["runs"].pop()
        self.assertEqual(groups.plan(data).reasons["dialog"], "insufficient")

    def test_first_glob_match_including_parent_directory_is_unique(self):
        data = measure(inventory(A, B, C))
        out = parsed(data)
        # Match either the file or a parent, as described in yabridge's README.
        for path in (A + "/Contents/x86_64-linux/Voice.so", B, C, "Backup/" + C, C + ".bak", "FX/Голос2.so"):
            parents = [path, *(str(p) for p in Path(path).parents)]
            matches = [pattern for pattern in out if any(fnmatchcase(p, pattern) for p in parents)]
            expected = [A] if path.startswith(A + "/") else [path] if path in (B, C) else []
            self.assertEqual(matches, expected)

    def test_explicit_shared_cannot_bypass_a_negative_or_missing_measurement(self):
        data = inventory()
        data["plugins"][A]["mode"] = "shared"
        self.assertEqual(groups.plan(data).blocked, ("dialog",))
        measure(data)
        self.assertTrue(parsed(data)[A]["group"])
        data["chains"]["dialog"]["evidence"]["runs"][1]["isolated"]["xruns"] = 1
        self.assertEqual(groups.plan(data).blocked, ("dialog",))
        self.assertNotIn("group", parsed(data)[A])
        data["plugins"][A]["mode"] = "auto"
        self.assertFalse(groups.plan(data).blocked)
        self.assertNotIn("group", parsed(data)[A])

    def test_other_chains_keep_their_groups_when_a_plugin_is_forbidden(self):
        data = measure(inventory())
        name = parsed(data)[A]["group"]
        data["plugins"][C] = plugin(mode="isolated")
        data["chains"]["independent"] = chain(C, C)
        result = parsed(data)
        self.assertTrue(name)
        self.assertEqual(result[A]["group"], name)
        self.assertNotIn("group", result[C])

    def test_bad_metrics_never_become_savings(self):
        for value in [False, -1, 0, "50", None, 1.0, float("nan"), float("inf")]:
            data = measure(inventory())
            data["chains"]["dialog"]["evidence"]["runs"][0]["shared"]["cpu_us"] = value
            with self.assertRaises(ValueError):
                groups.plan(data)

    def test_manual_modes_and_unassigned_plugins(self):
        data = inventory()
        data["plugins"][C] = plugin(mode="shared")
        self.assertIn(C, groups.plan(measure(data)).blocked)
        data["plugins"][C]["mode"] = "isolated"
        data["chains"]["dialog"]["mode"] = "isolated"
        self.assertFalse(groups.plan(data).blocked)
        self.assertTrue(all("group" not in p for p in parsed(data).values()))


class FileTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.tmp = Path(work.name)

    def cli(self, data, *args, status=0):
        payload = data if isinstance(data, bytes) else json.dumps(data).encode()
        proc = subprocess.run([sys.executable, "-B", str(Path(groups.__file__).resolve()), *args],
                              cwd=self.tmp, input=payload, capture_output=True, timeout=10)
        self.assertEqual(proc.returncode, status, proc.stderr)
        return proc.stdout.decode()

    def test_safe_preview_and_exclusive_creation(self):
        data = inventory()
        preview = self.cli(data, status=2)
        self.assertIn("signature=", preview)
        self.assertNotIn("group", tomllib.loads(preview)[A])
        self.cli(data, "--write-plan", "a.plan.toml", status=2)
        self.assertFalse(list(self.tmp.iterdir()))
        expected = self.cli(measure(data))
        self.assertFalse(list(self.tmp.iterdir()))
        self.cli(data, "--write-plan", "a.plan.toml")
        target = self.tmp / "a.plan.toml"
        self.assertEqual(target.read_text(encoding="utf-8"), expected)
        self.assertFalse(target.stat().st_mode & 0o077)
        data["chains"]["dialog"]["mode"] = "isolated"
        self.cli(data, "--write-plan", "a.plan.toml", status=2)
        self.assertEqual(target.read_text(encoding="utf-8"), expected)

    def test_foreign_files_and_symlinks_untouched(self):
        existing = self.tmp / "yabridge.toml"
        existing.write_bytes(b"untouched")
        (self.tmp / "link.plan.toml").symlink_to(existing)
        (self.tmp / "broken.plan.toml").symlink_to(self.tmp / "absent")
        for name in ("yabridge.toml", "../out.plan.toml", "link.plan.toml", "broken.plan.toml", str(existing)):
            self.cli(measure(inventory()), "--write-plan", name, status=2)
        self.assertEqual(existing.read_bytes(), b"untouched")
        self.assertFalse((self.tmp / "absent").exists())

    def test_invalid_input_is_rejected_before_writing(self):
        for payload in [b"{}", b"\xff", b'{"a":1,"a":2}', b'{"x":{"mode":0,"mode":1}}', b"x" * (groups.MAX_INPUT + 1)]:
            self.cli(payload, "--write-plan", "a.plan.toml", status=2)
        self.assertFalse(list(self.tmp.iterdir()))


if __name__ == "__main__":
    unittest.main()
