# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic paired launch plans and Ardour snapshots. No external binaries required."""
import copy
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("identity", HERE / "identity.py")
identity = importlib.util.module_from_spec(spec)
spec.loader.exec_module(identity)


def snapshot(first="1279750193", second="1279750194"):
    return f"""<Session><Routes>
    <Route name="Gain"><Processor type="lxvst" name="Keys" id="190" count="1" unique-id="{first}"/></Route>
    <Route name="Alternate"><Processor type="lxvst" name="Keys" id="264" count="1" unique-id="{second}"/></Route>
    </Routes></Session>""".encode()


def preview(body):
    return dict(body, ok=True, dry_run=True, sha256=identity.digest(body))


class Identity(unittest.TestCase):
    def setUp(self):
        self.body = dict(schema=1, mode="paired-vst2", root="/studio", profiles=[],
                         runtime=dict(WINELOADER="/studio/bin/wine", WINESERVER="/studio/bin/wineserver"))
        routes = {}
        for i, name in enumerate(("Gain", "Alternate")):
            prefix = "/profile/Пара " + str(i)
            dll = prefix + "/drive_c/Program Files/Keys.dll"
            key = 0x4c477031 + i
            routes[name] = dict(id=key, prefix=prefix, dll=dll)
            self.body["profiles"].append(dict(prefix=prefix, revision=str(i) * 64, modules=[dict(dll=dll, ids=[key])]))
        self.first, self.second = [p["modules"][0] for p in self.body["profiles"]]
        self.approved = dict(routes=routes, sha256=identity.digest(self.body))

    def test_equal_filenames_and_display_names(self):
        for raw in (None, snapshot()):
            self.assertEqual(identity.check(preview(self.body), self.approved, raw),
                             {"Gain": 1279750193, "Alternate": 1279750194})

    def test_collision_survives_rename(self):
        self.second["dll"] += ".renamed.dll"
        self.second["ids"] = self.first["ids"]
        with self.assertRaisesRegex(ValueError, "Повторный VST2 ID"):
            identity.check(preview(self.body), self.approved)

    def test_signed_unsigned_alias(self):
        self.first["ids"] = [-1]
        self.second["ids"] = [4294967295]
        with self.assertRaisesRegex(ValueError, "Повторный VST2 ID"):
            identity.check(preview(self.body), self.approved)

    def test_signed_session_id(self):
        self.second["ids"] = [4294967295]
        self.approved["routes"]["Alternate"]["id"] = -1
        self.approved["sha256"] = identity.digest(self.body)
        self.assertEqual(identity.check(preview(self.body), self.approved, snapshot(second="-1"))["Alternate"], -1)
        with self.assertRaises(ValueError):
            identity.check(preview(self.body), self.approved, snapshot(second="4294967295"))

    def test_bad_or_shell_id(self):
        for ids in ([], [0], [1, 2], [True], ["1"], [-2147483649], [4294967296]):
            self.second["ids"] = ids
            with self.subTest(ids=ids), self.assertRaises(ValueError):
                identity.inventory(preview(self.body))

    def test_rename_requires_path_and_digest(self):
        self.second["dll"] = self.second["dll"].replace("Keys", "Renamed")
        new = preview(self.body)
        with self.assertRaisesRegex(ValueError, "полный путь DLL"):
            identity.check(new, self.approved, snapshot())
        self.approved["routes"]["Alternate"]["dll"] = self.second["dll"]
        with self.assertRaisesRegex(ValueError, "Изменился план"):
            identity.check(new, self.approved, snapshot())
        self.approved["sha256"] = new["sha256"]
        identity.check(new, self.approved, snapshot())

    def test_stale_rescan_same_filename(self):
        self.body["profiles"][1]["revision"] = "b" * 64
        with self.assertRaisesRegex(ValueError, "Изменился план"):
            identity.check(preview(self.body), self.approved)

    def test_swapped_ids_new_digest(self):
        self.first["ids"], self.second["ids"] = self.second["ids"], self.first["ids"]
        self.approved["sha256"] = identity.digest(self.body)
        with self.assertRaisesRegex(ValueError, "полный путь DLL"):
            identity.check(preview(self.body), self.approved, snapshot())

    def test_missing_uid_never_use_display_name(self):
        for raw in (snapshot("Keys"), snapshot("Lab Gain Probe"), snapshot("01279750193"),
                    snapshot("1279750194", "1279750193"), snapshot(second="1279750193"),
                    snapshot().replace(b'type="lxvst"', b'type="windows-vst"'),
                    snapshot().replace(b'id="264"', b'id="190"'), snapshot().replace(b'count="1"', b'count="2"'),
                    snapshot().replace(b'Alternate', b'Gain'), b'<!DOCTYPE Session>' + snapshot(), b'<Session>'):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                identity.check(preview(self.body), self.approved, raw)

    def test_ambiguous_path(self):
        for path in (self.first["dll"], "/other/Keys.dll", "Keys.dll", "/profile/Пара 1/drive_c/../Keys.dll",
                     "/profile/Пара 1/drive_c//Keys.dll", "/profile/Пара 1/drive_c/Keys.so"):
            self.second["dll"] = path
            with self.subTest(path=path), self.assertRaises(ValueError):
                identity.inventory(preview(self.body))

    def test_wrong_report(self):
        plan = preview(self.body)
        for override in (dict(ok=False), dict(dry_run=1), dict(schema=True), dict(mode="single"),
                         dict(extra=True), dict(sha256="0" * 64)):
            with self.subTest(override=override), self.assertRaises(ValueError):
                identity.check(dict(plan, **override), self.approved)
        self.body["runtime"]["WINEPREFIX"] = ""
        with self.assertRaises(ValueError):
            identity.inventory(preview(self.body))

    def test_ambiguous_approval(self):
        dup = copy.deepcopy(self.approved)
        dup["routes"]["Gain"] = dup["routes"]["Alternate"]
        with self.assertRaises(ValueError):
            identity.check(preview(self.body), dup)

    def test_cli_json(self):
        with tempfile.TemporaryDirectory() as td:
            files = [Path(td) / name for name in ("plan.json", "approved.json", "test.ardour")]
            cmd = [sys.executable, "-IB", str(HERE / "identity.py"), "--plan", files[0],
                   "--approved", files[1], "--session", files[2]]
            files[0].write_text(json.dumps(preview(self.body)))
            files[1].write_text(json.dumps(self.approved))
            files[2].write_bytes(snapshot())
            for expected in (0, 1):
                result = subprocess.run(cmd, capture_output=True, timeout=5, cwd=td)
                self.assertEqual(result.returncode, expected, result.stderr)
                self.assertEqual(json.loads(result.stdout)["ok"], not expected)
                files[1].write_text('{"sha256":"bad",' + files[1].read_text()[1:])


if __name__ == "__main__":
    unittest.main()
