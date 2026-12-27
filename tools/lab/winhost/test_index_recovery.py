# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-02. Stop only our synthetic publisher at an exact filesystem operation."""
import errno
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import traceback
import unittest
from unittest.mock import patch

if __package__:
    from . import test_index as synthetic
else:
    import test_index as synthetic

index = synthetic.index
CRASH = 79
RUNTIME = {"kind": "wine"}


class Restart(unittest.TestCase):
    def setUp(self):
        self.f = f = synthetic.Fixture()
        f.setUp()
        f.provider = "dawlab-1"
        self.addCleanup(f.doCleanups)
        f.prefix = f.prefix.rename(f.root/"Студия 'А' [№ 1] +音")
        self.pointer = f.store/"gpui.json"
        self.active = f.active
        self.journal = self.active.with_suffix(".transaction")
        (f.prefix/"Тест #1.dll").write_text("1")

    def snapshot(self):
        return {p: (p.stat().st_ino, p.read_bytes()) for p in (self.pointer, self.active)
                if p.exists()}

    def baseline(self, runtime=RUNTIME):
        self.f.scan(runtime=runtime)
        return self.snapshot()

    def open_choice(self):
        return index.selection_path(self.f.root/"windows", self.f.root)

    def interrupt(self, when, runtime=RUNTIME):
        # The scanner still runs its real subprocess. _exit bypasses all Python
        # cleanup, including finally clauses. No PID besides our own is touched.
        replace = os.replace

        def rename(src, dst):
            if ((when == "before" and dst == self.pointer)
                    or (when == "unpublished" and dst == self.journal)):
                os._exit(CRASH)
            replace(src, dst)
            if ((when == "prepared" and dst == self.journal)
                    or (when in ("between", "recover") and dst == self.pointer)
                    or (when == "after" and dst == self.active)):
                os._exit(CRASH)

        child = os.fork()
        if not child:
            try:
                with patch.object(os, "replace", rename):
                    if when == "recover":
                        self.open_choice()
                    else:
                        self.f.scan(runtime=runtime)
            except BaseException:
                traceback.print_exc()
            os._exit(1)
        _, status = os.waitpid(child, 0)
        self.assertEqual(os.waitstatus_to_exitcode(status), CRASH, when)

    def restart(self):
        # catalog.py calls selection_path before it reads the selected runtime.
        # Deliberately start a fresh interpreter, without another scan.
        script = """import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import windows_index
root = Path(sys.argv[2])
windows_index.selection_path(root/"windows", root)
"""
        events = self.f.events.read_bytes()
        subprocess.run([sys.executable, "-IB", "-c", script, str(Path(index.__file__).parent),
                        str(self.f.root)], check=True, timeout=10, cwd=self.f.root,
                       env=dict(HOME=str(self.f.root), PATH="/usr/bin:/bin"))
        self.assertEqual(self.f.events.read_bytes(), events)

    def test_interruption_between_renames(self):
        old = self.baseline()
        (self.f.prefix/"B.dll").write_text("2")
        self.interrupt("between")
        partial = self.snapshot()
        self.assertEqual(partial[self.active], old[self.active])
        self.assertNotEqual(partial[self.pointer], old[self.pointer])
        self.restart()
        self.assertEqual(self.snapshot(), old)
        self.restart()
        self.assertEqual(self.snapshot(), old)
        self.f.scan(runtime=RUNTIME)
        self.f.assert_consistent()

    def test_before_and_after_publication(self):
        old = self.baseline()
        (self.f.prefix/"B.dll").write_text("2")
        before = self.f.pointers()
        for phase in ("prepared", "before"):
            with self.subTest(phase=phase):
                self.interrupt(phase)
                self.restart()
                self.assertEqual(self.f.pointers(), before)
        self.interrupt("after")
        committed = self.snapshot()
        self.assertNotEqual(committed[self.active], old[self.active])
        self.restart()
        self.assertEqual(self.snapshot(), committed)
        self.f.assert_consistent()

    def test_same_selection_bytes_do_not_make_a_commit(self):
        old = self.baseline(runtime=None)
        self.interrupt("between", runtime=None)
        self.restart()
        self.assertEqual(self.snapshot(), old)
        self.interrupt("after", runtime=None)
        committed = self.snapshot()
        self.assertEqual(committed[self.active][1], old[self.active][1])
        self.assertNotEqual(committed[self.active][0], old[self.active][0])
        self.restart()
        self.assertEqual(self.snapshot(), committed)

    def test_first_activation(self):
        self.interrupt("between")
        self.restart()
        self.assertEqual(self.snapshot(), {})
        self.f.scan(runtime=RUNTIME)
        self.assertEqual(json.loads(self.active.read_bytes())["keys"], {"1": 102})

    def test_stop_before_journal_does_not_change_live_files(self):
        old = self.baseline()
        self.interrupt("unpublished")
        self.assertFalse(self.journal.exists())
        self.restart()
        self.assertEqual(self.snapshot(), old)
        self.assertEqual(self.f.scan(runtime=RUNTIME)["count"], 1)

    def test_switch_prefix_does_not_lose_the_previous_catalog(self):
        old = self.baseline()
        first = self.pointer
        self.f.store = self.f.store.parent/("b"*64)
        self.f.store.mkdir(mode=0o700)
        self.f.prefix = self.f.root/"Другой префикс"
        self.f.prefix.mkdir()
        (self.f.prefix/"B.dll").write_text("2")
        self.pointer = self.f.store/"gpui.json"
        self.interrupt("between")
        self.restart()
        self.assertEqual(self.snapshot(), {self.active: old[self.active]})
        self.f.scan(runtime=RUNTIME)
        self.f.assert_consistent()
        self.assertEqual((first.stat().st_ino, first.read_bytes()), old[first])

    def test_incomplete_profile_after_publication_keeps_working_revision(self):
        old = self.baseline()

        def document():
            return self.f.store/json.loads(self.pointer.read_bytes())["profile"]/"profile.json"

        previous = document()
        original = previous.read_bytes()
        for content in (b"{", b'{"revision":"edited"}', None):
            with self.subTest(content=content):
                self.interrupt("after")
                current = document()
                if content is None:
                    current.unlink()
                else:
                    current.write_bytes(content)
                self.restart()
                self.assertEqual(self.snapshot(), old)
                self.assertEqual(previous.read_bytes(), original)
                if content is not None:
                    self.assertEqual(current.read_bytes(), content)

    def test_bad_profile_cannot_release_backups_even_without_restart(self):
        old = self.baseline()
        replace = os.replace

        def truncate(src, dst):
            replace(src, dst)
            if dst == self.active and self.snapshot()[self.active] != old[self.active]:
                revision = json.loads(self.pointer.read_bytes())["profile"]
                (self.f.store/revision/"profile.json").write_bytes(b"{")

        with patch.object(os, "replace", truncate), self.assertRaises(OSError) as exc:
            self.f.scan(runtime=RUNTIME)
        self.assertEqual(exc.exception.errno, errno.EIO)
        self.assertEqual(self.snapshot(), old)
        self.assertFalse(self.journal.exists())

    def test_partial_selection_and_another_exit_during_repair(self):
        old = self.baseline()
        self.interrupt("after")
        self.active.write_bytes(b'{"keys":')
        self.interrupt("recover")
        self.assertEqual(self.snapshot()[self.pointer], old[self.pointer])
        self.assertTrue(self.journal.exists())
        self.restart()
        self.assertEqual(self.snapshot(), old)
        saved, = self.active.parent.glob(".*.damaged-*")
        self.assertEqual(saved.read_bytes(), b'{"keys":')
        self.assertFalse(self.journal.exists())

    def test_truncated_index_and_missing_index(self):
        old = self.baseline()
        self.interrupt("between")
        self.pointer.write_bytes(b"{")
        self.restart()
        self.assertEqual(self.snapshot(), old)
        saved, = self.f.store.glob(".*.damaged-*")
        self.assertEqual(saved.read_bytes(), b"{")
        self.interrupt("after")
        self.pointer.unlink()
        self.restart()
        self.assertEqual(self.snapshot(), old)
        self.assertEqual(saved.read_bytes(), b"{")

    def test_readonly_and_busy_retry(self):
        old = self.baseline()
        self.interrupt("between")
        interrupted = self.f.pointers()
        with self.active.with_suffix(".lock").open("rb") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.open_choice()
        self.assertEqual(self.f.pointers(), interrupted)
        fail = OSError(errno.EROFS, "read-only")
        with (patch.object(os, "replace", side_effect=fail),
              patch.object(os, "unlink", side_effect=fail),
              patch.object(os, "link", side_effect=fail)):
            with self.assertRaises(OSError) as exc:
                self.open_choice()
        self.assertEqual(exc.exception.errno, errno.EROFS)
        self.assertEqual(self.f.pointers(), interrupted)
        self.restart()
        self.assertEqual(self.snapshot(), old)

    def test_directory_sync_fails_after_first_rename(self):
        self.baseline()
        before = self.f.pointers()
        sync = index._sync_directory

        def fail(directory):
            if directory == self.f.store and self.snapshot()[self.pointer] != before[self.pointer]:
                raise OSError(errno.ENOSPC, "directory sync")
            sync(directory)

        with patch.object(index, "_sync_directory", fail), self.assertRaises(OSError) as exc:
            self.f.scan(runtime=RUNTIME)
        self.assertEqual(exc.exception.errno, errno.ENOSPC)
        self.assertEqual(self.f.pointers(), before)

    def test_short_write_does_not_publish(self):
        self.baseline()
        before = self.f.pointers()
        make_temp = tempfile.NamedTemporaryFile
        for position in (1, 2):
            # In the selection directory the choice is written before the journal.
            count = 0

            def short(*args, **kwargs):
                nonlocal count
                file = make_temp(*args, **kwargs)
                if Path(kwargs["dir"]) == self.active.parent:
                    count += 1
                    if count == position:
                        write = file.write
                        file.write = lambda data: write(data[:5])
                return file

            with self.subTest(position=position), patch.object(tempfile, "NamedTemporaryFile", short):
                with self.assertRaises(OSError):
                    self.f.scan(runtime=RUNTIME)
                self.assertEqual(self.f.pointers(), before)

    def test_cleanup_error_after_commit_is_retried_without_reverting(self):
        self.baseline()
        (self.f.prefix/"B.dll").write_text("2")
        unlink = os.unlink

        def fail(path, *args, **kwargs):
            if path == self.journal:
                raise OSError(errno.EROFS, "read-only")
            unlink(path, *args, **kwargs)

        with patch.object(os, "unlink", fail), self.assertLogs(index.__name__, "WARNING"):
            self.assertEqual(self.f.scan(runtime=RUNTIME)["count"], 2)
        committed = self.snapshot()
        self.assertTrue(self.journal.exists())
        self.restart()
        self.assertEqual(self.snapshot(), committed)
        self.f.assert_consistent()

    def test_partial_stage_is_not_needed_to_recover_or_deleted(self):
        old = self.baseline()
        self.interrupt("between")
        stage, = self.active.parent.glob(".gpui-stage-*")
        stage.write_bytes(b"partial")
        replace = os.replace
        failed = False

        def retry(src, dst):
            nonlocal failed
            if dst == self.pointer and not failed:
                failed = True
                raise OSError(errno.ENOSPC, "first attempt")
            replace(src, dst)

        with patch.object(os, "replace", retry):
            self.open_choice()
        self.assertTrue(failed)
        self.assertEqual(self.snapshot(), old)
        self.assertEqual(stage.read_bytes(), b"partial")
        self.assertFalse(self.journal.exists())

    def test_incomplete_or_redirected_journal(self):
        old = self.baseline()
        self.interrupt("between")
        raw = self.journal.read_bytes()
        record = json.loads(raw)
        unsafe_stage = dict(record["index"], stage="../unrelated")
        for content in (raw[:20], json.dumps(dict(record, key="../outside")).encode(),
                        json.dumps(dict(record, index=unsafe_stage)).encode()):
            with self.subTest(content=content[:20]):
                self.journal.write_bytes(content)
                pending = self.f.pointers()
                with self.assertRaises(ValueError):
                    self.open_choice()
                self.assertEqual(self.f.pointers(), pending)
        self.journal.write_bytes(raw)
        self.restart()
        self.assertEqual(self.snapshot(), old)

    def test_preserve_edits_replacements_and_symlink_targets(self):
        old = self.baseline()
        self.interrupt("between")
        raw = self.pointer.read_bytes()
        self.pointer.write_bytes(b'{"personal": true}')
        pending = self.f.pointers()
        with self.assertRaises(ValueError):
            self.open_choice()
        self.assertEqual(self.f.pointers(), pending)
        self.pointer.write_bytes(raw)
        saved = self.pointer.rename(self.f.root/"saved")
        other = self.f.root/"чужой файл"
        other.write_bytes(b"keep")
        self.pointer.symlink_to(other)
        with self.assertRaises(OSError) as exc:
            self.open_choice()
        self.assertEqual(exc.exception.errno, errno.ELOOP)
        self.assertTrue(self.pointer.is_symlink())
        self.assertEqual(other.read_bytes(), b"keep")
        self.pointer.unlink()
        self.pointer.write_bytes(raw)
        self.pointer.chmod(0o600)
        pending = self.f.pointers()
        with self.assertRaises(ValueError):
            self.open_choice()
        self.assertEqual(self.f.pointers(), pending)
        saved.replace(self.pointer)
        self.restart()
        self.assertEqual(self.snapshot(), old)

    def test_missing_backup_prevents_half_restore(self):
        old = self.baseline()
        self.interrupt("after")
        self.active.unlink()
        backup, = self.active.parent.glob(".*.previous-*")
        saved = backup.rename(self.f.root/"backup")
        pending = self.f.pointers()
        with self.assertRaises(ValueError):
            self.open_choice()
        self.assertEqual(self.f.pointers(), pending)
        saved.rename(backup)
        self.restart()
        self.assertEqual(self.snapshot(), old)


if __name__ == "__main__":
    unittest.main()
