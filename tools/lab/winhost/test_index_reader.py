# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the C++ catalog reader against a real Python writer in a disposable kit.

Needs a C++17 compiler, nlohmann/json.hpp and pkg-config glib-2.0. No Waf,
engine build, GUI, Wine, real plugin or user prefix is used.
"""
from dataclasses import dataclass
import fcntl
import hashlib
import json
import os
from pathlib import Path
import select
import subprocess as sp
import sys
import tempfile
import unittest
from unittest.mock import patch
import uuid

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent/"engine"))
import windows_index as index


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def put(path, raw=b"synthetic"):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    path.write_bytes(raw)
    path.chmod(0o600)
    return path


def pin(path):
    put(path).chmod(0o700)
    return dict(path=str(path), sha256=digest(path.read_bytes()))


@dataclass
class Profile:
    pointer: Path
    data: dict
    selection: dict


class Reader(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="VST проверка #1 ")
        cls.addClassCleanup(temp.cleanup)
        cls.work = Path(temp.name).resolve()
        cls.box = cls.work/"DAW-Lab-Linux-67"
        cls.wine = put(cls.box/"runtime/wine/bin/wine")
        put(cls.wine.with_name("wineserver"))
        host = cls.work/"GPUI/host"
        cls.adapter = put(host/"dawlab-host-vst2.so", b"fixture, not a library")
        cls.reader = host/"reader"
        env = dict(PATH="/usr/bin:/bin", HOME=str(cls.work), TMPDIR=str(cls.work))
        flags = sp.check_output(["pkg-config", "--cflags", "--libs", "glib-2.0"],
                                text=True, env=env).split()
        sp.run(["c++", "-std=c++17", "-O0", "-g0", HERE/"test_index_reader.cc",
                "-o", cls.reader, *flags, "-ldl"], check=True, env=env, cwd=cls.work, timeout=90)

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=self.work)
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.home = self.root/"home"
        self.home.mkdir()
        self.windows = self.root/"dawlab9/windows"
        self.prefix = self.windows/"default/pfx"
        self.active = index.selection_path(self.windows, self.box)
        self.lock = self.active.with_suffix(".lock")
        self.journal = self.active.with_suffix(".transaction")
        self.old = self.profile(self.prefix)
        self.activate(self.old)

    def profile(self, prefix, *, custom=False, legacy=False):
        target = put(prefix/"drive_c/Тест + [音].dll")
        put(prefix/"system.reg")
        loader = self.wine
        if custom:
            kit = self.root/"Внешний Wine"
            loader = kit/"bin/wine64"
            runtime = dict(kind="wine", loader=pin(loader), server=pin(kit/"bin/wineserver"),
                           ntdll=pin(kit/"lib/wine/ntdll.so"))
        key = digest(b"\0".join(map(os.fsencode, (self.box, prefix, loader))))
        base = self.windows/"scan"/key
        rev = base/("rev-"+uuid.uuid4().hex)
        base.mkdir(mode=0o700, parents=True, exist_ok=True)
        module = put(rev/"home/.vst/yabridge/A.so", self.adapter.read_bytes())
        module.with_suffix(".dll").symlink_to(target)
        put(rev/"gpui/A.v2i")
        env = dict(WINEPREFIX=str(prefix), WINELOADER=str(loader),
                   WINESERVER=str(loader.with_name("wineserver")))
        provider = "legacy" if legacy else "dawlab-1"
        info = dict(prefix=str(prefix), wine=str(loader), profile=str(rev), provider=provider,
                    environment=env, root=str(self.box), targets=[str(target)])
        if custom:
            info["runtime"] = runtime
        raw = json.dumps(info).encode()
        put(rev/"profile.json", raw)
        sha = digest(raw)
        if legacy:
            index.publish(base/"current.json", dict(sha256=sha, profile=str(rev)))
        data = dict(profile=rev.name, provider=provider, sha256=sha, keys={"synth": 102},
                    modules=[dict(module="A.so", v3=False, cache="A.v2i", ids=["synth"])])
        selection = dict(prefix=str(prefix), keys=dict(data["keys"]))
        if custom:
            selection["runtimes"] = {str(prefix): dict(key=key, sha256=sha)}
        return Profile(base/"gpui.json", data, selection)

    def activate(self, item):
        with index._selection_lock(self.active):
            index.publish_profile(item.pointer, item.data, self.active, item.selection)

    def start(self):
        return sp.Popen([self.reader], cwd=self.home, text=True, stdin=sp.PIPE,
                        stdout=sp.PIPE, stderr=sp.PIPE,
                        env=dict(HOME=str(self.home), PATH="/usr/bin:/bin"))

    def read(self, *, interleave=None, pause="invalid_index", **options):
        request = json.dumps(dict(data=str(self.root), pause=pause if interleave else "", **options))+"\n"
        with self.start() as child:
            try:
                if interleave:
                    child.stdin.write(request)
                    child.stdin.flush()
                    self.assertTrue(select.select([child.stdout], [], [], 5)[0], "reader blocked")
                    self.assertEqual(child.stdout.readline(), "reading\n")
                    interleave()
                    request = "resume\n"
                output, err = child.communicate(request, timeout=5)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
        self.assertEqual(child.returncode, 0, err)
        result = json.loads(output)
        result["diagnostic"] = err
        return result

    def accepted(self, item, **options):
        result = self.read(**options)
        self.assertTrue(result["loaded"], result)
        self.assertEqual(result["state"]["generation"], item.data["sha256"])
        return result["state"]

    def rejected(self, reason=None, **options):
        result = self.read(**options)
        self.assertFalse(result["loaded"], result)
        self.assertTrue(result["unchanged"], result)
        if reason:
            self.assertIn(reason, result["diagnostic"])
        return result

    def test_writer_excludes_readers_even_for_cached_or_pinned_profiles(self):
        def snapshot():
            return {p: (p.lstat().st_ino, p.lstat().st_ctime_ns, p.read_bytes() if p.is_file() else None)
                    for p in self.windows.rglob("*")}

        with index._selection_lock(self.active):
            before = snapshot()
            self.rejected("busy")
            self.rejected("busy", pinned=str(self.prefix), previous=str(self.prefix),
                          generation=self.old.data["sha256"])
            self.assertEqual(snapshot(), before)
            self.assertFalse(list(self.home.iterdir()))
        self.accepted(self.old)

    def test_reader_excludes_only_writers(self):
        def contend():
            self.accepted(self.old)
            with self.assertRaises(BlockingIOError), index._selection_lock(self.active):
                self.fail("writer entered during read")

        self.accepted(self.old, interleave=contend)
        with index._selection_lock(self.active):
            pass

    def test_writer_exit_and_recovery(self):
        for phase in ("prepared", "index", "selection"):
            with self.subTest(phase=phase):
                pending = self.profile(self.prefix)
                stop = dict(prepared=self.journal, index=pending.pointer, selection=self.active)[phase]
                replace = os.replace

                def crash(src, dst):
                    replace(src, dst)
                    if dst == stop:
                        os._exit(79)

                child = os.fork()
                if not child:
                    try:
                        with patch.object(os, "replace", crash):
                            self.activate(pending)
                    finally:
                        os._exit(1)
                _, status = os.waitpid(child, 0)
                self.assertEqual(os.waitstatus_to_exitcode(status), 79)
                marker = self.journal.read_bytes()
                self.rejected("transaction", pinned=str(self.prefix), previous=str(self.prefix))
                self.rejected("transaction", previous=str(self.prefix), used=False)
                self.assertEqual(marker, self.journal.read_bytes())
                index.selection_path(self.windows, self.box)
                self.accepted(pending if phase == "selection" else self.old)

    def test_missing_and_replaced_lock_during_read(self):
        self.lock.unlink()
        self.rejected("changed", interleave=lambda: self.lock.touch(mode=0o600))
        self.accepted(self.old)

        def replace_lock():
            self.lock.rename(self.root/"saved")
            self.lock.touch(mode=0o600)

        self.rejected("changed", previous=str(self.prefix), generation=self.old.data["sha256"],
                      interleave=replace_lock)
        self.rejected("transaction", interleave=lambda: self.journal.touch(mode=0o600))

    def test_same_bytes_at_a_new_name_are_a_different_generation(self):
        self.lock.unlink()

        def rewrite():
            index.publish(self.active, self.old.selection)

        self.rejected("changed", interleave=rewrite)
        self.accepted(self.old)
        self.assertFalse(self.lock.exists())

    def test_new_generation_during_external_runtime_validation(self):
        prefix = self.root/"Внешний префикс"
        first = self.profile(prefix, custom=True)
        second = self.profile(prefix, custom=True)
        self.activate(first)
        self.rejected("changed", interleave=lambda: self.activate(second), pause="wine_file")
        self.accepted(second)

    def test_late_busy_keeps_live_classes_and_cached_generation(self):
        prefix = self.root/"Внешний префикс"
        custom = self.profile(prefix, custom=True)
        self.activate(custom)
        with self.lock.open("rb") as held:
            def begin_write():
                fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)

            self.rejected("busy", pinned=str(prefix), previous=str(prefix),
                          generation=custom.data["sha256"], interleave=begin_write, pause="wine_file")
        self.accepted(custom)

    def test_same_content_replacement_of_pinned_executable(self):
        prefix = self.root/"Внешний префикс"
        custom = self.profile(prefix, custom=True)
        self.activate(custom)
        loader = self.root/"Внешний Wine/bin/wine64"

        def replace_file():
            other = put(loader.with_name("replacement"), loader.read_bytes())
            other.chmod(0o700)
            other.replace(loader)

        self.rejected("changed", interleave=replace_file, pause="wine_file")
        self.accepted(custom)

    def test_revision_and_descriptor_replacement(self):
        prefix = self.root/"Иной префикс"
        custom = self.profile(prefix, custom=True)
        self.activate(custom)
        rev = custom.pointer.parent/custom.data["profile"]

        def redirect():
            other = rev.rename(self.root/"saved")
            rev.symlink_to(other, target_is_directory=True)

        def rewrite():
            document = rev/"profile.json"
            put(rev/"replacement", document.read_bytes()).replace(document)

        for swap in (rewrite, redirect):
            with self.subTest(swap=swap.__name__):
                self.rejected("changed", pinned=str(prefix), interleave=swap, pause="wine_file")

    def test_writer_can_publish_during_registration_of_an_immutable_revision(self):
        next_profile = self.profile(self.prefix)
        self.accepted(self.old, interleave=lambda: self.activate(next_profile), pause="register")
        self.accepted(next_profile)

    def test_read_only_with_and_without_existing_lock(self):
        self.lock.chmod(0o400)
        self.active.chmod(0o400)
        self.windows.chmod(0o500)
        try:
            self.accepted(self.old)
            self.assertEqual(self.lock.stat().st_mode & 0o777, 0o400)
        finally:
            self.windows.chmod(0o700)
        self.lock.unlink()
        self.windows.chmod(0o500)
        try:
            self.accepted(self.old)
            self.assertFalse(self.lock.exists())
        finally:
            self.windows.chmod(0o700)

    def test_read_only_without_lock_or_selection(self):
        self.lock.unlink()
        self.active.unlink()
        self.windows.chmod(0o500)
        try:
            self.accepted(self.old)
            self.accepted(self.old, pinned=str(self.prefix))
            self.assertFalse(self.lock.exists())
            self.assertFalse(self.active.exists())
        finally:
            self.windows.chmod(0o700)

    def test_legacy_current_uses_its_directory_lock(self):
        legacy = self.profile(self.prefix, legacy=True)
        self.activate(legacy)
        self.active.unlink()
        self.lock.unlink()
        # A cached digest exercises the complete legacy pointer validation
        # without requiring or loading any genuine historical adapter.
        cached = dict(previous=str(self.prefix), generation=legacy.data["sha256"])
        self.accepted(legacy, **cached)
        # A prefix-only selection has no runtime map to trust. For legacy
        # catalogs the matching current.json above is still mandatory.
        index.publish(self.active, dict(prefix=str(self.prefix)))
        self.accepted(legacy, **cached)
        directory = os.open(legacy.pointer.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.rejected("busy", **cached)
        finally:
            os.close(directory)
        index.publish(legacy.pointer.parent/"current.json", dict(sha256="", profile="stale"))
        self.rejected(**cached)

    def test_pinned_runtime_is_chosen_only_from_a_valid_selection(self):
        other = self.root/"Второй префикс"
        custom = self.profile(other, custom=True)
        self.activate(custom)
        state = self.accepted(custom)
        self.assertEqual(state["WINELOADER"], str(self.root/"Внешний Wine/bin/wine64"))
        self.assertEqual(self.accepted(self.old, pinned=str(self.prefix))["WINELOADER"], str(self.wine))
        self.rejected(previous=str(self.prefix))
        choice = dict(custom.selection, prefix=str(self.prefix), keys={"synth": 102, "extra": 104})
        index.publish(self.active, choice)
        self.accepted(custom, pinned=str(other))
        choice["runtimes"][str(other)]["sha256"] = "0"*64
        index.publish(self.active, choice)
        self.rejected(pinned=str(other))

    def test_missing_modern_selection_does_not_activate_orphan_index(self):
        self.active.unlink()
        self.rejected()
        self.rejected(pinned=str(self.prefix), previous=str(self.prefix))

    def test_invalid_selection_never_falls_back_to_bundled(self):
        for invalid in ({}, dict(self.old.selection, runtimes=[]),
                        dict(self.old.selection, keys={"synth": 103})):
            with self.subTest(invalid=invalid):
                index.publish(self.active, invalid)
                self.rejected(pinned=str(self.prefix))
        self.active.unlink()
        self.active.symlink_to(self.root/"missing")
        self.rejected()

    def test_unsafe_control_files_are_never_followed_or_repaired(self):
        sentinel = put(self.root/"keep")
        self.journal.symlink_to(self.root/"missing")
        self.rejected("transaction")
        self.journal.unlink()
        self.lock.unlink()
        self.lock.symlink_to(sentinel)
        self.rejected()
        self.lock.unlink()
        os.mkfifo(self.lock, mode=0o600)
        self.rejected()
        self.assertTrue(self.lock.is_fifo())
        self.assertEqual(sentinel.read_bytes(), b"synthetic")


if __name__ == "__main__":
    unittest.main()
