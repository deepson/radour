# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-01. Real child processes, disposable profiles and synthetic scanner inputs."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"engine"))
import windows_index as index

SCANNER = '''#!/usr/bin/python3 -I
import os, signal, sys, time
from pathlib import Path
import xml.etree.ElementTree as ET
bundle = Path(sys.argv[-1])
v3 = bundle.suffix == ".vst3"
module = next(bundle.rglob("*.so")) if v3 else bundle
peer = module.parents[1]/"x86_64-win"/(module.stem+".vst3") if v3 else module.with_suffix(".dll")
with Path(os.environ["EVENTS"]).open("a") as out:
    print(module.stem, file=out)
data = peer.read_text()
if data == "hang":
    time.sleep(20)
if data == "crash":
    os.kill(os.getpid(), signal.SIGTERM)
if data == "no-cache":
    sys.exit(0)
root = ET.Element("VST3Cache" if v3 else "VST2Cache")
root.set("module" if v3 else "binary", str(module))
root.set("bundle", str(bundle))
root.set("dawlab-windows-stat", "test")
for uid in data.split(","):
    node = ET.SubElement(root, "VST3Info" if v3 else "VST2Info")
    node.set("can_process_replace", "1")
    node.set("uid" if v3 else "id", uid)
    node.set("version", "1.25")
    node.set("name", module.stem)
folder = Path(os.environ["XDG_CACHE_HOME"])/"fixture"/"vst"
folder.mkdir(parents=True)
ET.ElementTree(root).write(folder/(module.stem+".v2i"))
'''


class Fixture(unittest.TestCase):
    def setUp(self):
        private = tempfile.TemporaryDirectory()
        self.addCleanup(private.cleanup)
        self.root = Path(private.name).resolve()
        self.prefix = self.root/"prefix"
        self.prefix.mkdir()
        self.store = self.root/"windows"/"scan"/"fixture"
        self.store.mkdir(parents=True)
        self.events = self.root/"events"
        self.active = index.selection_path(self.root/"windows", self.root)
        for program in ("ardour-vst-scanner", "ardour-vst3-scanner"):
            path = self.root/program
            path.write_text(SCANNER)
            path.chmod(0o700)

    def scan(self, retry=False, changed=False, runtime=None):
        profile = Path(tempfile.mkdtemp(dir=self.store))
        dirs = {}
        targets = []
        for path in self.prefix.iterdir():
            v3 = path.suffix == ".vst3"
            kind = "vst3" if v3 else "vst2"
            base = profile/kind
            dirs[kind] = str(base)
            targets.append(str(path))
            root = base/path.name/"Contents" if v3 else base
            module = (root/"x86_64-linux" if v3 else root)/(path.stem+".so")
            module.parent.mkdir(parents=True, exist_ok=True)
            module.touch()
            peer = (root/"x86_64-win" if v3 else root)/path.name
            peer.parent.mkdir(parents=True, exist_ok=True)
            peer.symlink_to(path)
        plan = dict(profile=str(profile), prefix=str(self.prefix), root=str(self.root),
                    scan=dirs, targets=targets, wine=str(self.root/"wine"), sha256="before", runtime=runtime)
        with patch.object(index, "SCAN_SECONDS", .65):
            return index.index_profile(self.root, {"EVENTS": str(self.events)}, plan,
                                       lambda: dict(sha256="after") if changed else plan,
                                       retry_failed=retry)

    def test_runtime_changes_are_blocked_before_scanning(self):
        (self.prefix/"Good.dll").write_text("1")
        bundled = index.bundled_index(self.root/"windows", self.root, self.prefix)
        bundled.parent.mkdir()
        bundled.write_text('{"keys":{}}')
        with self.assertRaisesRegex(ValueError, "комплектным Wine"):
            self.scan(runtime={"kind": "wine"})
        self.assertFalse(self.events.exists())
        self.assertFalse(self.active.exists())
        bundled.unlink()
        self.scan(runtime={"kind": "wine"})
        pinned = self.active.read_bytes()
        with self.assertRaisesRegex(ValueError, "загрузчик Wine"):
            self.scan()
        self.assertEqual(self.events.read_text().splitlines(), ["Good"])
        self.assertEqual(pinned, self.active.read_bytes())

    def test_quarantine_and_retry(self):
        good = self.prefix/"Тест.vst3"
        bad = self.prefix/"Bad.dll"
        hang = self.prefix/"Hang.dll"
        good.write_text("A")
        bad.write_text("crash")
        hang.write_text("hang")
        result = self.scan()
        self.assertEqual((result["count"], result["quarantined"]), (1, 2))
        report = index.previous(self.store)
        self.assertIn("сигнал", report[str(bad)]["reason"])
        self.assertIn("нет ответа", report[str(hang)]["reason"])
        self.assertEqual(report[str(good)]["classes"][0]["version"], "1.25")
        self.assertEqual(report[str(good)]["format"], "vst3")
        path = self.prefix/"drive_c"
        path.mkdir()
        try:
            rows = index.listing(self.prefix, {str(path/"Good.vst3"): "vst3", str(path/"Bad.dll"): "vst2"},
                                 {str(path/"Good.vst3"): report[str(good)], str(path/"Bad.dll"): report[str(bad)]})
            self.assertEqual(rows[0]["path"], "Bad.dll")
            self.assertTrue(rows[0]["failed"])
            self.assertIn("Карантин", rows[0]["title"])
            self.assertIn("1.25", rows[1]["title"])
        finally:
            path.rmdir()
        self.assertEqual(self.scan()["skipped"], 2)
        self.assertEqual(self.events.read_text().splitlines().count("Hang"), 1)
        # Preserve the old length and timestamp to exercise the content key.
        original = bad.stat()
        bad.write_text("12345")
        os.utime(bad, ns=(original.st_atime_ns, original.st_mtime_ns))
        self.assertEqual(self.scan()["count"], 2)
        self.assertEqual(self.events.read_text().splitlines().count("Bad"), 2)
        previous = json.loads(self.active.read_bytes())["keys"]
        self.assertEqual(self.scan(retry=True)["quarantined"], 1)
        self.assertEqual(self.events.read_text().splitlines().count("Hang"), 2)
        self.assertEqual(json.loads(self.active.read_bytes())["keys"], previous)

    def test_never_replace_a_working_index_on_failure(self):
        target = self.prefix/"Only.dll"
        target.write_text("1234")
        self.scan()
        pointer = self.store/"gpui.json"
        saved = self.active.read_bytes(), pointer.read_bytes()
        target.write_text("no-cache")
        with self.assertRaisesRegex(ValueError, "Нет доступных"):
            self.scan()
        self.assertEqual((self.active.read_bytes(), pointer.read_bytes()), saved)
        self.assertTrue(index.previous(self.store)[str(target)]["quarantined"])
        target.write_text("5678")
        with self.assertRaisesRegex(ValueError, "Профиль изменился"):
            self.scan(changed=True)
        self.assertEqual((self.active.read_bytes(), pointer.read_bytes()), saved)
        self.assertTrue(index.previous(self.store)[str(target)]["quarantined"])

    def test_class_collision_never_consumes_a_key(self):
        (self.prefix/"A.dll").write_text("1")
        (self.prefix/"B.dll").write_text("2,1")
        result = self.scan()
        self.assertEqual((result["skipped"], result["quarantined"]), (1, 0))
        self.assertEqual(json.loads(self.active.read_bytes())["keys"], {"1": 102})

    def test_report_must_be_private_and_not_redirected(self):
        path = self.store/"scan-results.json"
        path.symlink_to(self.events)
        with self.assertRaises(OSError):
            index.previous(self.store)
        path.unlink()
        path.write_text('{"schema":1,"files":{}}')
        path.chmod(0o644)
        with self.assertRaises(ValueError):
            index.previous(self.store)


if __name__ == "__main__":
    unittest.main()
