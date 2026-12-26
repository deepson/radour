#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Standalone regression suite. Compiles one worker and runs its cases sequentially."""
import argparse
import contextlib
import hashlib
import io
import os
from pathlib import Path
import stat
import struct
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
import builder
import freeze
import safety

options = None


class Synthetic(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if options is None:
            raise unittest.SkipTest("Run test_cli.py --build with an explicit trusted Waf build")
        tmp = tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        cls.job = freeze.Job(options.build, Path(tmp.name), options.sanitize)

    def tearDown(self):
        self.job.unchanged()

    def test_inspect(self):
        plan = self.job.inspect()
        self.assertEqual(plan["status"], "ready")
        self.assertEqual(plan["regions"], 500)
        self.assertEqual(plan["sidechain"], "off")
        self.assertEqual(plan["routing"], "stereo-identity")
        self.assertEqual(plan["latency"], 0)
        self.assertEqual(plan["end"], 118706)
        self.assertEqual(plan["prefixes"], freeze.PREFIXES)
        self.assertIsNone(plan["wav"])
        self.assertEqual(safety.snapshot(self.job.original), self.job.files)

    def test_prefix_and_complete_chain(self):
        prefix = self.job.render("expander,reverb", 3171)
        self.assertEqual((prefix["frames"], prefix["freeze_calls"], prefix["hit_calls"]), (121877, 1908, 0))
        self.assertEqual(prefix["invalidation"], "Stale->Empty")
        self.assertTrue(prefix["native_bit_exact"])
        self.assertNotEqual(prefix["stale_key"], prefix["key"])
        path = Path(prefix["wav"])
        try:
            self.assertEqual(path.parent.parent, Path("/tmp"))
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(path.parent.stat().st_mode), 0o700)
            self.assertEqual(path.stat().st_nlink, 1)
            pcm = safety.wave_pcm(safety.read_file(path), prefix["frames"], 2)
            self.assertEqual(hashlib.sha256(pcm).hexdigest(), prefix["pcm_sha256"])
            self.assertTrue(any(pcm[safety.END * 8:]), "Expected a non-silent reverb tail")
        finally:
            path.unlink()
            path.parent.rmdir()
        chain = self.job.render("expander", 3171, "chain", save=False)
        full = self.job.render("expander,reverb,eq", 3171, save=False)
        self.assertEqual(chain["suffix_blocks"], 954)
        self.assertEqual(full["suffix_blocks"], 0)
        self.assertEqual(chain["pcm_sha256"], full["pcm_sha256"])
        self.assertNotEqual(prefix["pcm_sha256"], full["pcm_sha256"])
        dry_tail = self.job.render("expander", 0, save=False)
        self.assertEqual(dry_tail["frames"], safety.END)
        self.assertTrue(dry_tail["native_bit_exact"])

    def test_private_runtime_and_stale_header(self):
        runtime = self.job.tmp / "runtime"
        self.assertEqual(self.job.env["LD_LIBRARY_PATH"], runtime)
        libs = list(runtime.glob("libardour.so*"))
        self.assertEqual(len(libs), 1)
        self.assertFalse(libs[0].is_symlink())
        self.assertFalse(libs[0].samefile(self.job.build / "libs/ardour/libardour.so"))
        with tempfile.TemporaryDirectory(dir=self.job.tmp) as source:
            build = Path(source) / "build"
            header = Path(source) / "libs/ardour/ardour/session.h"
            binary = build / "libs/ardour/libardour.so"
            for name in (header, binary):
                name.parent.mkdir(parents=True)
                safety.write_new(name, b"fixture")
            os.utime(binary, (1, 1))
            with self.assertRaisesRegex(ValueError, "newer than libardour"):
                builder.session_header(build)

    def test_batch_continuation_and_tail(self):
        result = self.job.incremental("expander,reverb", 3171, 320, [401, 463])
        self.assertEqual(result["decision"], "resume")
        self.assertTrue(result["dry_session_unchanged"])
        self.assertEqual(result["cold_calls"], 1908)
        self.assertEqual(result["initial_hit_calls"], 0)
        self.assertEqual(result["first_edit_frame"], 94999)
        self.assertEqual(result["preparation_blocks"], 320)
        self.assertEqual(result["reused_frames"], 81920)
        self.assertEqual((result["reused_blocks"], result["recomputed_blocks"]), (320, 157))
        self.assertEqual(result["total_blocks"], 477)
        self.assertEqual(result["repeat_hits"], 1)
        self.assertEqual(result["repeat_blocks"], 0)
        self.assertNotEqual(result["old_key"], result["new_key"])
        self.assertEqual(result["compared_samples"], 243754)
        self.assertEqual(result["mismatched_samples"], 0)
        self.assertEqual(result["max_abs_error"], 0)
        self.assertEqual(result["rms_error"], 0)
        self.assertGreater(result["dry_changed_frames"], 211)
        self.assertGreater(result["later_region_changes"], 0)
        self.assertGreater(result["gap_changes"], 0)
        self.assertGreater(result["tail_changes"], 0)
        self.assertGreaterEqual(result["nonzero_gap_frames"], result["gap_changes"])
        self.assertEqual(result["clip_only_wrong_frames"],
                         result["later_region_changes"] + result["gap_changes"] + result["tail_changes"])
        self.assertIsNone(result["wav"])
        lost = self.job.incremental("expander,reverb", 3171, 320, [401, 463], discard=True)
        self.assertEqual(lost["decision"], "full-lost-state")
        self.assertEqual((lost["reused_blocks"], lost["recomputed_blocks"], lost["fallback_calls"]), (0, 477, 954))
        self.assertEqual(lost["pcm_sha256"], result["pcm_sha256"])
        self.assertEqual(lost["repeat_blocks"], 0)

    def test_one_frame_before_checkpoint_forces_recompute(self):
        # Region 416 starts at 98559, one sample before the end of block 385.
        earlier = self.job.incremental("expander,reverb", 3171, 384, [416])
        later = self.job.incremental("expander,reverb", 3171, 385, [416])
        self.assertEqual(earlier["first_edit_frame"], 385 * 256 - 1)
        self.assertEqual(earlier["decision"], "resume")
        self.assertEqual(earlier["recomputed_blocks"], 93)
        self.assertEqual(later["decision"], "full-changed-history")
        self.assertEqual((later["reused_blocks"], later["recomputed_blocks"]), (0, 477))
        self.assertEqual(later["pcm_sha256"], earlier["pcm_sha256"])

    def test_edited_final_region_no_tail_and_three_inserts(self):
        result = self.job.incremental("expander,reverb,eq", 0, 462, [500])
        self.assertEqual(result["decision"], "resume")
        self.assertEqual(result["frames"], safety.END)
        self.assertEqual(result["recomputed_blocks"], 2)
        self.assertEqual(result["clip_only_wrong_frames"], 0)
        self.assertEqual(result["repeat_blocks"], 0)
        self.assertEqual(result["mismatched_samples"], 0)

    def test_no_checkpoint_survives_an_early_edit(self):
        result = self.job.incremental("expander,reverb", 3171, 320, [1, 401])
        self.assertEqual(result["decision"], "full-changed-history")
        self.assertEqual(result["reused_blocks"], 0)
        self.assertEqual(result["recomputed_blocks"], result["total_blocks"])
        self.assertEqual(result["fallback_calls"], 954)
        self.assertEqual(result["first_edit_frame"], 13)
        self.assertEqual(result["repeat_blocks"], 0)

    def test_edit_validation_and_error_measurement(self):
        for checkpoint, regions in ((0, [1]), (464, [1]), (1, []), (1, [0]), (1, [501]),
                                    (8, [2, 1]), (8, [1, 1])):
            with self.subTest(checkpoint=checkpoint, regions=regions), self.assertRaises(ValueError):
                self.job.incremental("expander,reverb", 0, checkpoint, regions)
        with self.assertRaises(ValueError):
            self.job.incremental("expander", 0, 1, [3])
        first = struct.pack("<ff", 0., 0.5)
        second = struct.pack("<ff", -0., 0.25)
        diff = freeze.accuracy(first, second)
        self.assertEqual(diff["mismatched_samples"], 2)
        self.assertEqual(diff["max_abs_error"], .25)
        self.assertAlmostEqual(diff["rms_error"], (.25 ** 2 / 2) ** .5)
        for invalid in (b"", first[:-1], struct.pack("<ff", float("nan"), .5)):
            with self.assertRaises(ValueError):
                freeze.accuracy(first, invalid)


    def test_cancel_before_and_during_both_passes(self):
        with mock.patch.object(freeze, "publish", side_effect=AssertionError("Published on cancel")):
            for calls in (0, 2, 1200, 1908):
                with self.subTest(after=calls):
                    result = self.job.render("expander,reverb", 3171, cancel=calls)
                    self.assertEqual(result["status"], "cancelled")
                    self.assertEqual(result["freeze_calls"], calls)
                    self.assertIsNone(result["wav"])

    def test_refused_by_real_core(self):
        for mode, reason in (("sidechain", "Sidechain detector"), ("pins", "Non-identity")):
            report, audio = self.job.copy_run(mode, 2, 3171)
            self.assertIn(reason, report["refused"])
            self.assertEqual(audio, b"")

    def test_only_explicit_choices(self):
        base = ["--build", "/tmp", "render"]
        for args in ([], ["--prefix", "expander"], ["--prefix", "reverb", "--tail", "1"],
                     ["--prefix", "expander", "--tail", "1", "--session", "external.ardour"],
                     ["--prefix", "expander", "--tail", "1", "--output", "existing.wav"],
                     ["--prefix", "expander", "--tail", "-1"],
                     ["--prefix", "expander", "--tail", "0", "--cancel-after", "10000"]):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as caught:
                freeze.arguments(base + args)
            self.assertEqual(caught.exception.code, 2)
        with mock.patch.object(freeze, "Job", side_effect=AssertionError("Started without a request")):
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(freeze.main([]), 0)

    def test_xml_and_source_refusals(self):
        files = self.job.files
        for old, new in ((b'name="take0.wav"', b'name="../take0.wav"'),
                         (b'name="take0.wav"', b'name="/other/take0.wav"'),
                         (b'type="diskreader"', b'type="lv2"'),
                         (b'type="amp"', b'type="send"'),
                         (b'other="Master/audio_in 2"', b'other="Master/audio_in 1"'),
                         (b'<IOPlugins/>', b'<IOPlugins><Plugin/></IOPlugins>'),
                         (b'c2NyaXB0cyA9IHt9IA==', b'YQ==')):
            with self.subTest(change=new):
                xml = files[safety.XML].replace(old, new, 1)
                self.assertNotEqual(xml, files[safety.XML])
                with self.assertRaises(ValueError):
                    safety.preflight({**files, safety.XML: xml})
        take = safety.FILES[1]
        with self.assertRaises(ValueError):
            safety.preflight({**files, take: files[take][:-4]})

    def test_changed_snapshot_is_not_loaded(self):
        changed = {**self.job.files, safety.XML: self.job.files[safety.XML] + b" "}
        with mock.patch.object(self.job, "files", changed), mock.patch.object(self.job, "worker") as worker:
            with self.assertRaisesRegex(ValueError, "Original session changed"):
                self.job.inspect()
            worker.assert_not_called()

    def test_links_and_unexpected_files(self):
        with tempfile.TemporaryDirectory(dir=self.job.tmp) as work:
            folder = Path(work)
            copy = folder / "Fixture"
            safety.clone(self.job.files, copy)
            take = copy / safety.FILES[1]
            link = folder / "alias"
            link.symlink_to(copy, target_is_directory=True)
            with self.assertRaises(OSError):
                safety.read_file(link / safety.FILES[1])
            with self.assertRaises(OSError):
                safety.snapshot(link)
            with tempfile.TemporaryDirectory(dir=self.job.tmp) as tmp, self.assertRaises(OSError):
                freeze.Job(link, Path(tmp))
            alias = folder / "hardlink"
            os.link(take, alias)
            with self.assertRaises(ValueError):
                safety.snapshot(copy)
            alias.unlink()
            take.unlink()
            take.symlink_to(copy / safety.FILES[2])
            with self.assertRaises(ValueError):
                safety.snapshot(copy)
            take.unlink()
            with self.assertRaises(ValueError):
                safety.snapshot(copy)
            os.mkfifo(take)
            with self.assertRaises(ValueError):
                safety.snapshot(copy)
            take.unlink()
            safety.write_new(take, self.job.files[safety.FILES[1]])
            safety.write_new(copy / "extra.ardour", b"unexpected")
            with self.assertRaises(ValueError):
                safety.snapshot(copy)

    def test_wav_validation_and_no_overwrite(self):
        report, wav = self.job.copy_run("native", 2, 3171)
        frames = safety.END + 3171
        ref = safety.wave_pcm(wav, frames, 2)
        self.assertEqual(hashlib.sha256(ref).hexdigest(), report["pcm"])
        with tempfile.TemporaryDirectory(dir=self.job.tmp) as work:
            folder = Path(work)
            final = folder / "frozen.wav"
            staging = folder / ".staging"
            short = bytearray(wav[:-8])
            struct.pack_into("<I", short, 4, len(short) - 8)
            for damaged in (b"", wav[:13], wav[:-1], bytes(short), wav + b"bad", wav[:-1] + bytes([wav[-1] ^ 1])):
                with self.assertRaises(ValueError):
                    safety.publish_in(folder, damaged, frames, ref)
                self.assertEqual(list(folder.iterdir()), [])
            with mock.patch("safety.os.write", return_value=len(wav) - 8), self.assertRaises(ValueError):
                safety.publish_in(folder, wav, frames, ref)
            with mock.patch("safety.os.fsync", side_effect=OSError("disk full")), self.assertRaises(OSError):
                safety.publish_in(folder, wav, frames, ref)
            self.assertEqual(list(folder.iterdir()), [])
            sentinel = folder / "source"
            safety.write_new(sentinel, b"preserve")
            for name in (staging, final):
                name.symlink_to(sentinel)
                with self.assertRaises(FileExistsError):
                    safety.publish_in(folder, wav, frames, ref)
                self.assertTrue(name.is_symlink())
                self.assertEqual(safety.read_file(sentinel), b"preserve")
                name.unlink()
            safety.write_new(final, b"old")
            with self.assertRaises(FileExistsError):
                safety.publish_in(folder, wav, frames, ref)
            self.assertEqual(safety.read_file(final), b"old")
            self.assertFalse(staging.exists())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", required=True, type=Path)
    parser.add_argument("--sanitize", action="store_true", help="Clang ASan + UBSan on locally compiled units")
    options = parser.parse_args()
    unittest.main(argv=[sys.argv[0]], verbosity=2)
