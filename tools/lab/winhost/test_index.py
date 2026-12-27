# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-01. Real child processes, disposable profiles and synthetic scanner inputs."""
import errno
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
import uuid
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
    # HOST-01 also exercises callers with no native profile descriptor.
    provider = "legacy"

    def setUp(self):
        private = tempfile.TemporaryDirectory(prefix="Индекс #1 [ø] ")
        self.addCleanup(private.cleanup)
        self.root = Path(private.name).resolve()
        self.prefix = self.root/"prefix"
        self.prefix.mkdir()
        self.store = self.root/"windows"/"scan"/("a"*64)
        self.store.mkdir(mode=0o700, parents=True)
        self.events = self.root/"events"
        self.active = index.selection_path(self.root/"windows", self.root)
        for program in ("ardour-vst-scanner", "ardour-vst3-scanner"):
            path = self.root/program
            path.write_text(SCANNER)
            path.chmod(0o700)

    def scan(self, retry=False, changed=False, runtime=None):
        profile = self.store/("rev-" + uuid.uuid4().hex)
        profile.mkdir(mode=0o700)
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
                    scan=dirs, targets=targets, wine=str(self.root/"wine"),
                    provider=self.provider, runtime=runtime)
        if self.provider == "dawlab-1":
            document = profile/"profile.json"
            raw = json.dumps(plan).encode()
            document.write_bytes(raw)
            document.chmod(0o600)
        else:
            raw = profile.name.encode()
        plan["sha256"] = hashlib.sha256(raw).hexdigest()
        with patch.object(index, "SCAN_SECONDS", .65):
            return index.index_profile(self.root, {"EVENTS": str(self.events)}, plan,
                                       lambda: dict(sha256="after") if changed else plan,
                                       retry_failed=retry)

    def pointers(self):
        # The diagnostic report survives even scans with no usable classes.
        return {p: (p.stat().st_ino, p.read_bytes())
                for directory in (self.active.parent, self.store)
                for p in directory.iterdir() if p.is_file() and p.name != "scan-results.json"}

    def test_selection_write_and_sync_fail_before_either_pointer_changes(self):
        runtime = {"kind": "wine"}
        (self.prefix/"A.dll").write_text("1")
        self.scan(runtime=runtime)
        before = self.pointers()
        (self.prefix/"B.dll").write_text("2")
        make_temp, sync = tempfile.NamedTemporaryFile, os.fsync

        for step in ("create", "write", "fsync"):
            with self.subTest(step=step):
                selected_fd = None

                def fail(*args):
                    pointer = self.store/"gpui.json"
                    self.assertEqual((pointer.stat().st_ino, pointer.read_bytes()), before[pointer])
                    raise OSError(errno.ENOSPC, step)

                def stage(*args, **kwargs):
                    nonlocal selected_fd
                    if Path(kwargs["dir"]) != self.active.parent:
                        return make_temp(*args, **kwargs)
                    if step == "create":
                        fail()
                    out = make_temp(*args, **kwargs)
                    selected_fd = out.fileno()
                    if step == "write":
                        out.write = fail
                    return out

                def flush(fd):
                    if fd == selected_fd and step == "fsync":
                        fail()
                    sync(fd)

                with patch.object(tempfile, "NamedTemporaryFile", stage), patch.object(os, "fsync", flush):
                    with self.assertRaises(OSError) as exc:
                        self.scan(runtime=runtime)
                self.assertEqual(exc.exception.errno, errno.ENOSPC)
                self.assertEqual(self.pointers(), before)
        self.scan(runtime=runtime)
        self.assert_consistent()

    def assert_consistent(self):
        active = json.loads(self.active.read_bytes())
        pointer = json.loads((self.store/"gpui.json").read_bytes())
        self.assertEqual(set(self.pointers()), {self.active, self.active.with_suffix(".lock"),
                                                self.store/"gpui.json"})
        self.assertEqual(active["keys"], {"1": 102, "2": 103})
        self.assertEqual(active["keys"], pointer["keys"])
        self.assertEqual(active["runtimes"][str(self.prefix)]["sha256"], pointer["sha256"])

    def test_first_selection_failure_removes_uncommitted_index(self):
        (self.prefix/"A.dll").write_text("1")
        replace, unlink = os.replace, os.unlink
        removals = 0

        def remove(path, *args, **kwargs):
            nonlocal removals
            if path == self.store/"gpui.json":
                removals += 1
                if removals == 1:
                    raise OSError(errno.ENOSPC, "first rollback")
            unlink(path, *args, **kwargs)

        def rename(src, dst):
            if dst == self.active:
                raise OSError(errno.ENOSPC, "first activation")
            replace(src, dst)

        with patch.object(os, "replace", rename), patch.object(os, "unlink", remove):
            with self.assertRaises(OSError) as exc:
                self.scan()
        self.assertEqual(removals, 2)
        self.assertEqual(exc.exception.errno, errno.ENOSPC)
        self.assertEqual(set(self.pointers()), {self.active.with_suffix(".lock")})
        runtime = {"kind": "wine"}
        self.assertEqual(self.scan(runtime=runtime)["count"], 1)

        # First publish to a different prefix must not move the old selection.
        first = self.store/"gpui.json"
        old = first.read_bytes(), self.active.read_bytes()
        self.store = self.store.parent/("b"*64)
        self.store.mkdir(mode=0o700)
        self.prefix = self.root/"second prefix"
        self.prefix.mkdir()
        (self.prefix/"B.dll").write_text("2")
        with patch.object(os, "replace", rename), self.assertRaises(OSError):
            self.scan(runtime=runtime)
        self.assertEqual((first.read_bytes(), self.active.read_bytes()), old)
        self.assertEqual(set(self.pointers()), {self.active.with_suffix(".lock"), self.active})
        self.scan(runtime=runtime)
        self.assert_consistent()
        self.assertEqual(len(json.loads(self.active.read_bytes())["runtimes"]), 2)

    def test_index_and_selection_rename_failures(self):
        runtime = {"kind": "wine"}
        (self.prefix/"A.dll").write_text("1")
        self.scan(runtime=runtime)
        before = self.pointers()
        (self.prefix/"B.dll").write_text("2")
        pointer = self.store/"gpui.json"
        with patch.object(os, "link", side_effect=OSError(errno.ENOSPC, "backup")):
            with self.assertRaises(OSError):
                self.scan(runtime=runtime)
        self.assertEqual(self.pointers(), before)
        replace, unlink = os.replace, os.unlink
        for step in ("index", "selection", "retry", "persistent", "cleanup"):
            with self.subTest(step=step):
                choice = None
                cleanup_failed = False
                restores = 0

                def rename(src, dst):
                    nonlocal choice, restores
                    if dst == self.active or (dst == pointer and step == "index"):
                        choice = src
                        raise OSError(errno.ENOSPC, "commit")
                    if dst == pointer and choice is not None:
                        restores += 1
                        if step in ("persistent", "cleanup") or (step == "retry" and restores == 1):
                            raise OSError(errno.EIO, "rollback")
                    replace(src, dst)

                def remove(path, *args, **kwargs):
                    nonlocal cleanup_failed
                    if step == "cleanup" and path == choice and not cleanup_failed:
                        cleanup_failed = True
                        raise OSError(errno.EIO, "cleanup")
                    unlink(path, *args, **kwargs)

                with patch.object(os, "replace", rename), patch.object(os, "unlink", remove):
                    with self.assertRaises(OSError) as exc:
                        self.scan(runtime=runtime)
                self.assertEqual(exc.exception.errno, errno.ENOSPC)
                self.assertEqual(cleanup_failed, step == "cleanup")
                if step in ("persistent", "cleanup"):
                    self.assertIn("откат", str(exc.exception))
                    self.assertEqual(exc.exception.__cause__.errno, errno.EIO)
                    journal = self.active.with_suffix(".transaction")
                    self.assertIn(journal.name, str(exc.exception))
                    backup, = self.store.glob(".gpui.json.previous-*")
                    self.assertEqual(backup.stat().st_ino, before[pointer][0])
                    # The next helper invocation recovers without scanning.
                    self.assertEqual(index.selection_path(self.root/"windows", self.root), self.active)
                self.assertEqual(restores, {"index": 0, "selection": 1}.get(step, 2))
                self.assertEqual(self.pointers(), before)
        self.scan(runtime=runtime)
        self.assert_consistent()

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
