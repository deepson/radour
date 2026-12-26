#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic Dummy acceptance tests. Build a single private helper for all cases."""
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

sys.dont_write_bytecode = True
import freeze
import session_cache as cache
from safety import AUDIO, END, TAKES, XML, read_file, seal, snapshot, wave_pcm, write_new


options = None


class GainCopies(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if options is None:
            raise unittest.SkipTest("Run test_session_cache.py --build with an explicit trusted build")
        tmp = tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        cls.job = freeze.Job(options.build, Path(tmp.name), gain_fixture=True)
        cls.files = cls.job.files

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=self.job.tmp)
        self.addCleanup(tmp.cleanup)
        self.results = Path(tmp.name)
        patch = mock.patch.object(cache, "TEMP", self.results)
        patch.start()
        self.addCleanup(patch.stop)

    def tearDown(self):
        self.job.unchanged()

    def test_inspect(self):
        info = cache.inspect(self.job)
        self.assertEqual((info["backend"], info["boundary"], info["regions"]), ("Dummy", "playlist", 500))
        self.assertEqual([x["region"] for x in info["candidates"]], [1, 2, 401, 463, 500])
        self.assertEqual(info["candidates"][2]["start"], 94999)
        self.assertTrue(all(x["chain"] == "region-gain" for x in info["candidates"]))
        self.assertEqual(list(self.results.iterdir()), [])

    def test_bake_and_undo(self):
        report = cache.bake(self.job, [1, 2, 401, 463, 500])
        self.assertEqual(report["before_pcm"], report["after_pcm"])
        self.assertEqual(report["before_pcm"], report["restored_pcm"])
        self.assertEqual((report["control_changed_frames"], report["remaining_gains"]), (1055, 0))
        self.assertEqual((report["compared_samples"], report["mismatched_samples"]), (237412, 0))
        self.assertEqual((report["max_abs_error"], report["rms_error"]), (0, 0))
        self.assertEqual(report["new_sources"], 6)
        original = Path(report["original"])
        cached = Path(report["cached"])
        parent = cached.parent.parent
        self.assertEqual(stat.S_IMODE(parent.stat().st_mode), 0o700)
        self.assertEqual(json.loads(read_file(parent / "report.json")), report)
        self.assertEqual(snapshot(original), self.files)
        self.assertEqual(read_file(cached / (XML + ".bak")), self.files[XML + ".bak"])
        self.assertNotEqual(seal(self.files), report["cached_sha256"])
        for name in TAKES:
            path = f"{AUDIO}/{name}"
            self.assertEqual(read_file(cached / path), self.files[path])
            self.assertFalse((original / path).samefile(cached / path))
        # A later edit to the cache must survive undo. No path is overwritten.
        (cached / XML).write_bytes(b"later edit")
        seen = set()
        for _ in range(2):
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(cache.main(["undo", "--receipt", report["undo_receipt"]]), 0)
            restored = Path(json.loads(out.getvalue())["restored"])
            self.assertNotIn(restored, seen)
            seen.add(restored)
            self.assertEqual(snapshot(restored), self.files)
            self.assertFalse((restored / XML).samefile(original / XML))
        self.assertEqual(read_file(cached / XML), b"later edit")
        self.assertEqual(snapshot(original), self.files)

    def test_shared_gain_subset(self):
        report = cache.bake(self.job, [2, 401])
        self.assertEqual((report["remaining_gains"], report["new_sources"]), (3, 2))
        self.assertEqual(report["control_changed_frames"], 422)
        self.assertTrue(report["native_bit_exact"])
        cached = Path(report["cached"])
        root = ET.fromstring(read_file(cached / XML))
        old = ET.fromstring(self.files[XML])
        self.assertEqual(ET.tostring(root.find("Routes")), ET.tostring(old.find("Routes")))
        self.assertEqual(len(root.findall("Sources/Source")), 4)
        ids = {}
        for source in root.findall("Sources/Source"):
            name = source.get("name")
            if name in TAKES:
                continue
            ids[source.get("id")] = name
        before = old.findall(cache.REGIONS)
        after = root.findall(cache.REGIONS)
        self.assertEqual(len(after), 500)
        for i, (a, b) in enumerate(zip(before, after), 1):
            if i in (2, 401):
                self.assertEqual(b.get("scale-amplitude"), "1")
                for c in (0, 1):
                    ref = b.get(f"source-{c}")
                    self.assertIn(ref, ids)
                    self.assertEqual(ref, b.get(f"master-source-{c}"))
                    self.assertEqual(ref, after[1].get(f"source-{c}"))
                    for kind in ("source", "master-source"):
                        a.set(f"{kind}-{c}", ref)
                a.set("scale-amplitude", "1")
            # All other state, including envelope, fades and every untouched region.
            self.assertEqual(ET.tostring(a), ET.tostring(b))
        for c, name in enumerate(TAKES):
            path = cached / AUDIO / ids[after[1].get(f"source-{c}")]
            pcm = wave_pcm(read_file(path), 8192, 1)
            raw = wave_pcm(self.files[f"{AUDIO}/{name}"], 8192, 1)
            self.assertEqual(pcm, b"".join(struct.pack("<f", x * .5) for x, in struct.iter_unpack("<f", raw)))

    def test_reject_unsafe_recipe(self):
        changes = {
            "unknown": lambda r: ET.SubElement(r.find(".//Route"), "OtherDSP"),
            "stateful": lambda r: ET.SubElement(r.find(".//Region"), "RegionFxPlugin", uri="urn:ardour:a-reverb"),
            "insert": lambda r: ET.SubElement(r.find(".//Route"), "Processor", type="lv2"),
            "time": lambda r: r.find(".//AutomationList").set("state", "Play"),
            "sidechain": lambda r: ET.SubElement(r.find(".//Processor"), "SideChain"),
            "envelope": lambda r: r.find(".//Region").set("envelope-active", "1"),
            "latency": lambda r: r.find(".//Processor").set("user-latency", "12"),
            "gain": lambda r: r.find(".//Region").set("scale-amplitude", "nan"),
            "trim": lambda r: r.find(".//Controllable[@name='trimcontrol']").set("value", "0.5"),
            "source": lambda r: r.find(".//Source").set("gain", "2"),
            "external": lambda r: r.find(".//Source").set("name", "../other.wav"),
            "missing": lambda r: r.find("Playlists/Playlist").remove(r.find(".//Region")),
        }
        for kind, change in changes.items():
            root = ET.fromstring(self.files[XML])
            change(root)
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                cache.candidates({**self.files, XML: ET.tostring(root)})
        self.assertFalse(list(self.results.iterdir()))

    def test_cli_rejects_input_before_build(self):
        cmd = ["bake", "--build", "unused"]
        good = ["--chain", "region-gain", "--region", "2"]
        with mock.patch.object(freeze, "Job", side_effect=AssertionError("Unexpected build")), \
                contextlib.redirect_stderr(io.StringIO()):
            for args in ([], ["--region", "2"], ["--chain", "reverb", "--region", "1"],
                         good + ["--session", "/tmp/other"], good + ["--output", "existing"]):
                with self.assertRaises(SystemExit) as exc:
                    cache.main(cmd + args)
                self.assertEqual(exc.exception.code, 2)
            for args in (["--region", "3"], ["--region", "2", "--region", "2"],
                         ["--region", "401", "--region", "2"]):
                self.assertEqual(cache.main(cmd + ["--chain", "region-gain"] + args), 1)
            for token in ("", "a" * 32, "../anything", "f" * 32 + "." + "a" * 64):
                self.assertEqual(cache.main(["undo", "--receipt", token]), 1)
        self.assertFalse(list(self.results.iterdir()))

    def test_no_publication_on_mismatch(self):
        before = bytes(END * 8)
        altered = bytearray(before)
        altered[13 * 8] = 1
        with mock.patch.object(cache, "native", side_effect=[before, altered, altered]), \
                self.assertRaisesRegex(ValueError, "does not match"):
            cache.bake(self.job, [1])
        with mock.patch.object(cache, "native", side_effect=[before, altered, before, altered]), \
                self.assertRaisesRegex(ValueError, "Restored playlist changed"):
            cache.bake(self.job, [1])
        self.assertFalse(list(self.results.iterdir()))
        plan = list(cache.candidates(self.files).values())[:1]
        with self.assertRaises(ValueError):
            cache.check_control(before, before, plan)
        altered[0] = 1
        with self.assertRaises(ValueError):
            cache.check_control(before, altered, plan)

    def test_undo_damage_and_links(self):
        nonce = "1" * 32
        work = self.results / ("d5-cache-" + nonce)
        work.mkdir(mode=0o700)
        token = nonce + "." + seal(self.files)
        original = work / "original/Fixture"
        original.parent.mkdir()
        cache.copy_tree(self.files, original)
        write_new(work / "receipt", token.encode())
        self.assertEqual(cache.recover(token), self.files)
        backup = original / (XML + ".bak")
        real = backup.rename(work / "elsewhere")
        for kind in ("missing", "symlink", "hardlink", "short", "modified"):
            if kind == "symlink":
                backup.symlink_to(real)
            elif kind == "hardlink":
                os.link(real, backup)
            elif kind in ("short", "modified"):
                write_new(backup, b"x" if kind == "short" else b"x" + read_file(real)[1:])
            with self.subTest(kind=kind), self.assertRaises((OSError, ValueError)):
                cache.undo(token)
            if kind != "missing":
                backup.unlink()
        real.rename(backup)
        moved = original.rename(work / "saved")
        original.symlink_to(moved, target_is_directory=True)
        with self.assertRaises(OSError):
            cache.undo(token)
        self.assertEqual(list(self.results.iterdir()), [work])

    def test_no_clobber_and_incomplete_writes(self):
        existing = self.results / "preserve"
        existing.mkdir()
        write_new(existing / "original", b"keep")
        with self.assertRaises(FileExistsError):
            cache.copy_tree(self.files, existing)
        raw = self.files[f"{AUDIO}/{TAKES[0]}"]
        for bad in (raw[:-4], raw[:-4] + struct.pack("<f", float("nan"))):
            with self.assertRaises(ValueError):
                cache.scale_take(bad, .5)
        with mock.patch.object(os, "write", return_value=2), self.assertRaises(ValueError):
            with cache.fresh("d5-restored-") as new:
                cache.copy_tree(self.files, new / "Fixture")
        self.assertEqual(list(self.results.iterdir()), [existing])
        self.assertEqual(read_file(existing / "original"), b"keep")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", required=True, type=Path)
    options = parser.parse_args()
    unittest.main(argv=[sys.argv[0]], verbosity=2)
