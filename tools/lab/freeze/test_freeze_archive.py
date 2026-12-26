#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Archive acceptance. Two independent profiles, no shared D5 result or worker."""
import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import stat
import struct
import sys
import tempfile
import unittest
from unittest import mock
import xml.etree.ElementTree as ET
import zipfile

sys.dont_write_bytecode = True
import freeze
import freeze_archive as arc
from effect_cache import FX_AUDIO, fx_snapshot
from safety import XML, read_file, seal, snapshot, write_new


options = None


class Publication(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="d5-publish-", dir="/tmp")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dest = self.root / "example.d5.zip"

    def test_only_version_stamp_may_vary(self):
        def stamp(name, modified=None):
            return {XML: f'<ProgramVersion created-with="{name}" modified-with="{modified or name}"/>'.encode()}

        earlier = "DAWLab 9.8-407-gc5c808f"
        newer = "DAWLab 9.8-425-gdd83b0b"
        arc.match_fixture(stamp(newer), stamp(earlier))
        for bad in (stamp("DAWLab 10-425-gdd83b0b"), stamp(earlier, newer), stamp("other"),
                    {XML: stamp(earlier)[XML] + b"<Plugin/>"}):
            with self.assertRaises(ValueError):
                arc.match_fixture(stamp(newer), bad)

    def test_existing_paths_and_links(self):
        write_new(self.dest, b"preserve")
        alias = self.root / "alias.d5.zip"
        alias.symlink_to(self.dest)
        folder = self.root / "empty"
        folder.mkdir()
        link = self.root / "alias"
        link.symlink_to(folder)
        for path in (self.dest, alias, folder, link / "result"):
            with self.assertRaises(OSError):
                arc.archive_publish(path, lambda _: self.fail("Unexpected preparation"))
        with self.assertRaises(ValueError):
            arc.archive_load(alias)
        self.assertEqual(read_file(self.dest), b"preserve")
        self.assertFalse(list(folder.iterdir()))

    def test_race_with_existing_file_or_empty_directory(self):
        for kind in ("file", "dir"):
            path = self.root / kind

            def prepare(target, fd):
                if kind == "file":
                    os.write(fd, b"new")
                    write_new(path, b"earlier")
                else:
                    write_new(target / "test", b"new")
                    path.mkdir()
                return {}

            with self.assertRaises(FileExistsError):
                arc.archive_publish(path, prepare, folder=kind == "dir")
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["dir", "file"])
        self.assertEqual(read_file(self.root / "file"), b"earlier")
        self.assertFalse(list((self.root / "dir").iterdir()))

    def test_fault_before_publish(self):
        def prepare(target, fd):
            arc.require(os.write(fd, b"test") == 4, "short")
            return {}

        for patch in (mock.patch.object(os, "write", return_value=2),
                      mock.patch.object(os, "fsync", side_effect=OSError("sync")),
                      mock.patch.object(arc, "archive_commit", side_effect=OSError("commit"))):
            with patch, self.assertRaises((ValueError, OSError)):
                arc.archive_publish(self.dest, prepare)
            self.assertFalse(list(self.root.iterdir()))

        def interrupted(target, fd):
            write_new(target / "partial", b"incomplete")
            raise KeyboardInterrupt

        with self.assertRaises(KeyboardInterrupt):
            arc.archive_publish(self.dest, interrupted, folder=True)
        self.assertFalse(list(self.root.iterdir()))

    def test_staged_directory_open_failure(self):
        real = os.open

        def fail_stage(name, *args, **kwargs):
            if str(name).startswith(".d5-stage-"):
                raise OSError("open directory")
            return real(name, *args, **kwargs)

        with mock.patch.object(os, "open", fail_stage), self.assertRaisesRegex(OSError, "open directory"):
            arc.archive_publish(self.dest, lambda *_: self.fail("Unexpected preparation"), folder=True)
        self.assertEqual(list(self.root.iterdir()), [])

    def test_postcommit_failure_is_reported(self):
        def prepare(target, fd):
            os.write(fd, b"complete")
            return {"status": "created"}

        with mock.patch.object(os, "fsync", side_effect=[None, OSError("directory sync")]):
            report = arc.archive_publish(self.dest, prepare)
        self.assertEqual(report["status"], "created")
        self.assertIn("durability unknown", report["warnings"][0])
        self.assertEqual(read_file(self.dest), b"complete")
        self.assertEqual(list(self.root.iterdir()), [self.dest])

    def test_closed_cli(self):
        with mock.patch.object(freeze, "Job", side_effect=AssertionError("Unexpected build")), \
                contextlib.redirect_stderr(io.StringIO()):
            for name in ("bad.zip", "bad.ardour", "unmarked"):
                self.assertEqual(arc.main(["verify", "--archive", str(self.root / name)]), 1)
            for args in (["--session", "other"], ["--plugin", "unknown"], ["--prefix", "reverb"]):
                with self.assertRaises(SystemExit) as exc:
                    arc.main(["create", "--archive", str(self.dest), "--build", "unused",
                              "--prefix", "expander,reverb", "--tail", "3171", *args])
                self.assertEqual(exc.exception.code, 2)
        self.assertFalse(list(self.root.iterdir()))


class Transfer(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if options is None:
            raise unittest.SkipTest("Specify a trusted --build for native archive tests")
        tmp = tempfile.TemporaryDirectory(prefix="d5-relocated-", dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        cls.folder = Path(tmp.name)
        cls.archive = cls.folder / "Переезд 1.d5.zip"
        cls.workers = []
        with tempfile.TemporaryDirectory(prefix="d5-old-", dir="/tmp") as old:
            cls.old = Path(old)
            initial = cls.old / "first.d5.zip"
            args = arc.archive_parser()[0].parse_args(["create", "--archive", str(initial),
                                                      "--prefix", "expander,reverb", "--tail", "3171"])
            cls.report = arc.archive_action(args, cls.make_job)
            write_new(cls.archive, read_file(initial, arc.D5_LIMIT))
        cls.blob = read_file(cls.archive, arc.D5_LIMIT)

    @classmethod
    def make_job(cls, work):
        cls.workers.append(work)
        return freeze.Job(options.build, work)

    def test_move_restore(self):
        self.assertFalse(self.old.exists())
        self.assertFalse(self.workers[0].exists())
        self.assertEqual(list(self.folder.iterdir()), [self.archive])
        self.assertEqual(stat.S_IMODE(self.archive.stat().st_mode), 0o600)
        digest = self.report["sha256"]
        self.assertEqual(digest, arc.sha(self.blob))
        target = self.folder / "Повторная загрузка"
        args = arc.archive_parser()[0].parse_args(["restore", "--archive", str(self.archive),
                                                   "--sha256", digest, "--dest", str(target)])
        result = arc.archive_action(args, self.make_job)
        self.assertEqual(result["status"], "restored")
        self.assertEqual(result["warnings"], [])
        self.assertEqual(len(set(self.workers)), 2)
        self.assertTrue(all(not p.exists() for p in self.workers))
        proof = result["proof"]
        self.assertEqual(proof, self.report["proof"])
        self.assertEqual(proof, json.loads(read_file(target / "manifest.json")))
        self.assertEqual(proof["dry_pcm"], proof["restored_input_pcm"])
        self.assertEqual(proof["prefix_pcm"], proof["replay_pcm"])
        self.assertEqual(proof["baked_pcm"], proof["restored_pcm"])
        self.assertNotEqual(proof["prefix_pcm"], proof["baked_pcm"])
        self.assertEqual((proof["compared_samples"], proof["mismatched_samples"]), (243754, 0))
        self.assertEqual((proof["max_abs_error"], proof["rms_error"]), (0, 0))
        dry = snapshot(target / "dry/Fixture")
        original = fx_snapshot(target / "restored/Fixture")
        baked = fx_snapshot(target / "baked/Fixture", baked=True)
        self.assertEqual(proof["trees"], {"dry": seal(dry), "original": seal(original), "baked": seal(baked)})
        self.assertEqual(original[XML + ".bak"], dry[XML])
        self.assertEqual(len(ET.fromstring(original[XML]).findall("Playlists/Playlist/Region")), 500)
        regions = ET.fromstring(baked[XML]).findall("Playlists/Playlist/Region")
        self.assertEqual(len(regions), 4)
        self.assertEqual(proof["cuts"], [0, 303, 94999, 118706, 121877])
        for r, start, end in zip(regions, proof["cuts"], proof["cuts"][1:]):
            self.assertEqual(r.get("start"), f"a{start * 5880}")
            self.assertEqual(r.get("length"), f"a{(end - start) * 5880}@a{start * 5880}")
            self.assertEqual((r.get("fade-in-active"), r.get("fade-out-active")), ("0", "0"))
        with self.assertRaises(FileExistsError):
            arc.archive_action(args, lambda _: self.fail("Rebuilt for an occupied destination"))
        self.assertEqual(read_file(self.archive, arc.D5_LIMIT), self.blob)
        self.assertEqual(fx_snapshot(target / "restored/Fixture"), original)

    def test_bad_zip_and_integrity(self):
        with self.assertRaises(ValueError):
            arc.archive_load(self.archive, "0" * 64)
        with zipfile.ZipFile(io.BytesIO(self.blob)) as archive:
            items = archive.infolist()
            self.assertEqual(len(items), 17)
            self.assertTrue(all(not name.startswith("/") for name in archive.namelist()))
        for blob in (b"", self.blob[:-1], self.blob + b"extra", self.blob[:123] + bytes([self.blob[123] ^ 1]) + self.blob[124:]):
            with self.assertRaises(ValueError):
                arc.archive_decode(blob)
        # Recompute the public outer checksum. Structural checks must still reject the archive.
        offset = self.blob.index(b"PK\x01\x02")
        for field, value in ((38, struct.pack("<I", (stat.S_IFLNK | 0o777) << 16)),
                             (24, struct.pack("<I", arc.D5_LIMIT + 1)), (46, b"../")):
            edited = bytearray(self.blob[:-64])
            edited[offset + field:offset + field + len(value)] = value
            with self.assertRaises((ValueError, zipfile.BadZipFile)):
                arc.archive_decode(bytes(edited) + arc.sha(edited).encode())

    def test_new_hashes_cannot_authorize_foreign_state(self):
        trees, proof = arc.archive_decode(self.blob)
        expected = trees["original"].copy()
        altered = trees["original"]
        altered[XML] = altered[XML].replace(b"urn:ardour:a-reverb", b"urn:unknown:module")
        self.assertNotEqual(altered, expected)
        proof["trees"]["original"] = seal(altered)
        forged = arc.archive_encode(trees, proof)
        saved, _ = arc.archive_decode(forged)
        fake_job = mock.Mock(files=trees["dry"])
        with mock.patch.object(arc, "fx_prepare", return_value=expected), self.assertRaisesRegex(ValueError, "fixture"):
            arc.archive_render(fake_job, proof["tail"], saved)
        fake_job.worker.assert_not_called()
        for part, name in (("baked", FX_AUDIO[0]), ("dry", XML + ".bak")):
            other = trees[part].copy()
            other[name] = other[name][:-1]
            with self.assertRaises(ValueError):
                arc.match_fixture(trees[part], other)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", required=True, type=Path)
    options = parser.parse_args()
    unittest.main(argv=[sys.argv[0]], verbosity=2)
