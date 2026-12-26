#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build once, move the installation, then exercise only the installed D5 preview."""
import argparse
import ctypes
import errno
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

sys.dont_write_bytecode = True
import ship
from safety import read_file, seal, snapshot, wave_pcm


options = None


def runtime_only():
    """Additional outer Landlock layer for a single-threaded Linux x86-64 test.

    The system loader, system libraries, Python and temporary files remain
    accessible. Files in /home and build tools cannot be read or run.
    Directory traversal is needed to pin every component from the root.
    The actual worker installs its own narrower policy on top of this one.
    """
    if platform.machine() != "x86_64":
        raise RuntimeError("The relocation test targets Linux x86-64")
    libc = ctypes.CDLL(None, use_errno=True)
    create, add, restrict = 444, 445, 446  # Linux x86-64 Landlock syscalls
    execute, read = 1, 4
    mask = ctypes.c_uint64(execute | read)

    def checked(value):
        if value < 0:
            raise OSError(ctypes.get_errno(), "Cannot enforce relocation test policy")
        return value

    rules = checked(libc.syscall(create, ctypes.byref(mask), ctypes.sizeof(mask), 0))
    for name in ("/usr/lib", "/usr/lib64", "/lib", "/lib64", "/tmp", "/usr/bin/python3", "/etc/ld.so.cache"):
        if not os.path.exists(name):
            continue
        fd = os.open(name, os.O_PATH)
        flags = mask.value if os.path.isdir(name) else read | (execute if name == "/usr/bin/python3" else 0)
        rule = ctypes.create_string_buffer(struct.pack("=Qi", flags, fd))
        checked(libc.syscall(add, rules, 1, ctypes.byref(rule), 0))
        os.close(fd)
    checked(libc.prctl(38, 1, 0, 0, 0))  # PR_SET_NO_NEW_PRIVS
    checked(libc.syscall(restrict, rules, 0))
    os.close(rules)
    # Check that the restrictions really apply before running the launcher.
    forbidden = [ship.ROOT / "tools/lab/freeze/worker.cc", Path("/usr/bin/readelf")]
    if options.build:
        forbidden.append(options.build.absolute() / "libs/ardour/libardour.so")
    for target in forbidden:
        if target.is_relative_to("/tmp"):
            continue  # in a temporary checkout only the PATH/tool restriction can be asserted
        try:
            fd = os.open(target, os.O_RDONLY)
        except FileNotFoundError:
            if target == Path("/usr/bin/readelf"):
                continue
            raise
        except PermissionError as error:
            if error.errno == errno.EACCES:
                continue
            raise
        os.close(fd)
        raise RuntimeError("Unexpected access to the build environment")


def tree(folder):
    return {path.name: (stat.S_IMODE(path.stat().st_mode), hashlib.sha256(read_file(path, ship.LIMIT)).digest())
            for path in folder.iterdir()}


class Distribution(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if options is None:
            raise unittest.SkipTest("Run test_ship.py --build with a trusted in-tree build")
        tmp = tempfile.TemporaryDirectory(prefix="d5-shipping-", dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        cls.work = Path(tmp.name)
        cls.origin = cls.work / "local preview"
        if options.build:
            cls.release = ship.ship(options.build, cls.origin)
        else:
            preview = options.preview.absolute()
            with ship.directory(preview) as parent:
                files = set(os.listdir(parent))
            expected = {ship.COMMAND, ship.ARCHIVE, ship.INDEX, "COPYING", "README.txt"}
            if files not in (expected, expected | {"COPYING-GPL3"}):
                raise ValueError("Unexpected installation contents")
            cls.origin.mkdir()
            for name in files:
                ship.write_new(cls.origin / name, read_file(preview / name, ship.LIMIT))
            cls.release = json.loads(read_file(cls.origin / ship.INDEX))
        cls.install = cls.work / "перенос с пробелами" / "D5: preview"
        cls.install.parent.mkdir()
        cls.origin.rename(cls.install)
        for path in cls.install.iterdir():
            path.chmod(0o500 if path.name == ship.COMMAND else 0o400)
        cls.install.chmod(0o500)
        cls.addClassCleanup(cls.install.chmod, 0o700)
        cls.before = tree(cls.install)

    def tearDown(self):
        self.assertFalse(self.origin.exists())
        self.assertEqual(tree(self.install), self.before)

    def launch(self, *args, status=0, package=None, limited=False):
        folder = package or self.install
        with tempfile.TemporaryDirectory(dir=self.work) as cwd:
            env = dict(PATH=cwd, HOME=cwd, XDG_CONFIG_HOME=cwd, XDG_CACHE_HOME=cwd, XDG_DATA_HOME=cwd,
                       LC_ALL="C.UTF-8", PYTHONPATH=cwd, PYTHONHOME=cwd, LV2_PATH=cwd, LADSPA_PATH=cwd)
            result = subprocess.run([folder / ship.COMMAND, *args], env=env, cwd=cwd,
                                    capture_output=True, timeout=160, text=True,
                                    preexec_fn=runtime_only if limited else None)
            self.assertEqual(result.returncode, status, result.stderr[-1500:])
            self.assertEqual(list(Path(cwd).iterdir()), [])
            return result

    def test_inventory(self):
        manifest = json.loads(read_file(self.install / ship.INDEX))
        self.assertEqual(manifest["fixture"], "synthetic")
        blob = read_file(self.install / ship.ARCHIVE, ship.LIMIT)
        self.assertEqual(hashlib.sha256(blob).hexdigest(), self.release["sha256"])
        launcher = read_file(self.install / ship.COMMAND).decode()
        self.assertEqual(ship.command(read_file(self.install / ship.INDEX), self.before), launcher.encode())
        for word in ("--build", "compile_worker", "pkg-config", str(ship.ROOT), str((options.build or options.preview).absolute())):
            self.assertNotIn(word, launcher)
        with zipfile.ZipFile(io.BytesIO(blob)) as archive:
            self.assertEqual(archive.namelist(), sorted(manifest["members"]))
            self.assertEqual(len([s for s in archive.namelist() if s.startswith("runtime/")]), 9)
            self.assertEqual([s for s in archive.namelist() if s.startswith("bundled/backends/")],
                             ["bundled/backends/dummy/libdummy_audiobackend.so"])
            self.assertEqual({s.split("/")[2] for s in archive.namelist() if s.startswith("bundled/LV2/")},
                             {"a-exp.lv2", "a-reverb.lv2", "a-eq.lv2", "reasonablesynth.lv2"})
            for name in archive.namelist():
                item = archive.read(name)
                self.assertEqual(hashlib.sha256(item).hexdigest(), manifest["members"][name]["sha256"])
                self.assertTrue(name.endswith(".ttl") or item.startswith(b"\x7fELF"))
        self.assertFalse(any(s.startswith("libardour") for s in manifest["system_needed"]))

    def test_relocated_without_build_or_tools(self):
        report = json.loads(self.launch("inspect", limited=True).stdout)
        self.assertEqual(report["status"], "ready")
        self.assertEqual(report["regions"], 500)
        self.assertTrue(report["dry_session_unchanged"])
        self.assertIsNone(report["wav"])

    def test_exact_wav_and_cancellation(self):
        args = ("render", "--prefix", "expander,reverb", "--tail", "3171", "--signal", "chain")
        report = json.loads(self.launch(*args, limited=True).stdout)
        wav = Path(report["wav"])
        self.assertEqual(wav.name, "frozen.wav")
        self.assertEqual(wav.parent.parent, Path("/tmp"))
        self.assertTrue(wav.parent.name.startswith("d5-result-"))
        self.assertFalse(wav.parent.is_symlink() or wav.is_symlink())
        try:
            pcm = wave_pcm(read_file(wav), 121877, 2)
            self.assertEqual(hashlib.sha256(pcm).hexdigest(), report["pcm_sha256"])
            self.assertTrue(report["native_bit_exact"] and report["dry_session_unchanged"])
            self.assertEqual((report["freeze_calls"], report["hit_calls"]), (1908, 0))
            self.assertEqual(report["invalidation"], "Stale->Empty")
        finally:
            wav.unlink()
            wav.parent.rmdir()
        stopped = json.loads(self.launch(*args, "--cancel-after", "1200", status=130).stdout)
        self.assertEqual(stopped["status"], "cancelled")
        self.assertIsNone(stopped["wav"])

    def test_partial_and_fallback(self):
        args = ("incremental", "--prefix", "expander,reverb", "--tail", "3171", "--checkpoint-blocks", "320",
                "--region", "401", "--region", "463")
        partial = json.loads(self.launch(*args, limited=True).stdout)
        self.assertEqual((partial["reused_blocks"], partial["recomputed_blocks"]), (320, 157))
        self.assertEqual((partial["repeat_blocks"], partial["mismatched_samples"]), (0, 0))
        self.assertIsNone(partial["wav"])
        full = json.loads(self.launch(*args, "--discard-state", limited=True).stdout)
        self.assertEqual(full["decision"], "full-lost-state")
        self.assertEqual(full["recomputed_blocks"], 477)
        self.assertEqual(partial["pcm_sha256"], full["pcm_sha256"])

    def own_result(self, name, prefix):
        path = Path(name)
        suffix = "original/Fixture" if prefix in ("d5-cache-", "d5-effects-") else "Fixture"
        self.assertRegex(name, rf"^/tmp/{prefix}[a-f0-9]{{32}}/{suffix}$")
        folder = Path("/tmp") / path.parts[2]
        self.assertEqual(folder.lstat().st_uid, os.geteuid())
        self.assertEqual(stat.S_IMODE(folder.lstat().st_mode), 0o700)
        self.addCleanup(shutil.rmtree, folder)
        return path

    def test_standalone_archive(self):
        def launch(*args):
            return json.loads(self.launch("archive", *args, limited=True).stdout)

        with tempfile.TemporaryDirectory(dir=self.work) as relocated:
            folder = Path(relocated)
            archive = folder / "вторая копия.d5.zip"
            with tempfile.TemporaryDirectory(dir=self.work) as old:
                start = Path(old) / "first.d5.zip"
                created = launch("create", "--prefix", "expander,reverb", "--tail", "3171", "--archive", start)
                self.assertEqual(list(Path(old).iterdir()), [start])
                start.rename(archive)
            self.assertFalse(Path(old).exists())
            digest = created["sha256"]
            self.assertEqual(launch("verify", "--archive", archive, "--sha256", digest)["status"], "intact")
            dest = folder / "restored"
            restored = launch("restore", "--archive", archive, "--dest", dest)
            self.assertEqual(restored["proof"], created["proof"])
            self.assertEqual(hashlib.sha256(read_file(archive)).hexdigest(), digest)
            self.assertEqual(seal(snapshot(dest / "dry/Fixture")), restored["proof"]["trees"]["dry"])
            self.launch("archive", "restore", "--archive", archive, "--dest", dest, status=1)
            self.launch("archive", "verify", "--archive", archive, "--build", "other", status=2)

    def test_standalone_effect_cache(self):
        def launch(*args):
            return json.loads(self.launch("effect-cache", *args, limited=True).stdout)

        report = launch("bake", "--prefix", "expander,reverb", "--tail", "3171")
        original = self.own_result(report["original"], "d5-effects-")
        self.assertEqual(report["reopened_prefix_pcm"], report["prefix_pcm"])
        self.assertEqual(report["after_pcm"], report["full_pcm"])
        self.assertEqual((report["tail_nonzero_frames"], report["hit_calls"]), (3171, 0))
        receipt = report["receipt"]
        self.assertEqual(launch("verify", "--receipt", receipt)["status"], "intact")
        cached = original.parent.parent / "cached/Fixture/Fixture.ardour"
        self.assertEqual(Path(report["cached"]), cached.parent)
        cached.write_bytes(b"synthetic subsequent edit")
        self.launch("effect-cache", "verify", "--receipt", receipt, status=1, limited=True)
        restored = launch("undo", "--receipt", receipt)
        copy = self.own_result(restored["restored"], "d5-unbaked-")
        self.assertEqual(snapshot(original, extra=("instant.xml",)), snapshot(copy, extra=("instant.xml",)))
        self.assertEqual(read_file(cached), b"synthetic subsequent edit")
        self.launch("effect-cache", "inspect", "--tail", "1", "--build", "other", status=2)

    def test_standalone_session_cache(self):
        def launch(*args):
            return json.loads(self.launch("session-cache", *args, limited=True).stdout)

        plan = launch("inspect")
        self.assertEqual([x["region"] for x in plan["candidates"]], [1, 2, 401, 463, 500])
        report = launch("bake", "--chain", "region-gain", "--region", "2", "--region", "401")
        original = self.own_result(report["original"], "d5-cache-")
        self.assertEqual(report["before_pcm"], plan["pcm_sha256"])
        self.assertEqual(report["after_pcm"], report["before_pcm"])
        self.assertEqual((report["control_changed_frames"], report["new_sources"]), (422, 2))
        restored = launch("undo", "--receipt", report["undo_receipt"])
        copy = self.own_result(restored["restored"], "d5-restored-")
        self.assertEqual(snapshot(original), snapshot(copy))
        self.assertEqual(seal(snapshot(copy)), report["original_sha256"])
        for flag in ("--session", "--build", "--plugin", "--output"):
            self.launch("session-cache", "inspect", flag, "other", status=2)

    def test_no_external_session_or_build(self):
        self.assertNotIn("--build", self.launch().stdout)
        for opt in ("--session", "--build", "--plugin", "--output"):
            result = self.launch("inspect", opt, "other", status=2)
            self.assertIn("unrecognized arguments", result.stderr)

    def test_corruption_and_links_fail_closed(self):
        for kind in ("missing", "extra", "modified", "truncated", "manifest", "symlink", "hardlink"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory(dir=self.work) as temp:
                root = Path(temp)
                copy = root / "damaged"
                shutil.copytree(self.install, copy)
                copy.chmod(0o700)
                path = copy / ship.ARCHIVE
                path.chmod(0o600)
                if kind == "missing":
                    path.unlink()
                elif kind == "extra":
                    (copy / "unexpected.so").touch()
                elif kind == "modified":
                    with path.open("r+b") as stream:
                        stream.seek(1024)
                        value = stream.read(1)
                        stream.seek(1024)
                        stream.write(bytes([value[0] ^ 1]))
                elif kind == "truncated":
                    os.truncate(path, 256)
                elif kind == "manifest":
                    (copy / ship.INDEX).chmod(0o600)
                    (copy / ship.INDEX).write_text("{}")
                else:
                    other = path.rename(root / "elsewhere")
                    if kind == "symlink":
                        path.symlink_to(other)
                    else:
                        os.link(other, path)
                result = self.launch("inspect", package=copy, status=1)
                self.assertIn("Refused:", result.stderr)
                self.assertNotIn("Worker failed", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_no_replace_or_partial_install(self):
        with tempfile.TemporaryDirectory(dir=self.work) as temp:
            root = Path(temp)
            dest = root / "existing"
            dest.mkdir()
            alias = root / "alias"
            alias.symlink_to(dest, target_is_directory=True)
            with mock.patch.object(ship, "make_files", side_effect=AssertionError("Unexpected build")):
                for path in (dest, alias, alias / "new"):
                    with self.assertRaises(OSError):
                        ship.ship(options.build, path)
            with ship.directory(root) as parent:
                fake = {ship.COMMAND: b"incomplete"}
                with mock.patch.object(ship, "smoke", side_effect=ValueError("incomplete")), self.assertRaises(ValueError):
                    ship.install(fake, root / "new", parent)
                with mock.patch.object(ship, "smoke"), self.assertRaises(FileExistsError):
                    ship.install(fake, dest, parent)
            self.assertEqual(sorted(p.name for p in root.iterdir()), ["alias", "existing"])
            self.assertEqual(list(dest.iterdir()), [])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--build", type=Path, help="Build and test from a trusted Waf tree")
    source.add_argument("--preview", type=Path, help="Test a copy of a trusted installed preview without compiling")
    options = parser.parse_args()
    unittest.main(argv=[sys.argv[0]], verbosity=2)
