#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the pinned Linux-61 ACE acceptance with temporary, generated audio only."""
import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
import ace_probe as ace
from wav_cache import parse_wav


PACKAGE = None


class GuardTests(unittest.TestCase):
    def test_existing_destination_rejected_before_build(self):
        with tempfile.TemporaryDirectory(dir="/tmp") as work:
            folder = Path(work)
            dest = folder / "existing"
            dest.write_bytes(b"untouched")
            for base, path in ((folder / "pkg", dest), (folder, folder / "inside")):
                stdout = io.StringIO()
                with contextlib.redirect_stdout(stdout), mock.patch.object(ace, "isolated_host",
                                                                           side_effect=AssertionError):
                    self.assertEqual(ace.main(["--package", str(base), "--dest", str(path)]), 1)
                self.assertEqual(json.loads(stdout.getvalue())["phase"], "destination")
            self.assertEqual(dest.read_bytes(), b"untouched")

    def test_reject_other_binary_or_link_without_executing_it(self):
        with tempfile.TemporaryDirectory(dir="/tmp") as work, mock.patch.object(ace.subprocess, "run",
                                                                               side_effect=AssertionError):
            folder = Path(work)
            stage = folder / ace.BUNDLE
            stage.mkdir(parents=True)
            binary = stage / "a-comp.so"
            binary.write_bytes(bytes(30048))
            with self.assertRaisesRegex(ValueError, "Unexpected Linux-61"):
                with ace.isolated_host(folder):
                    self.fail("unexpected launch")
            peer = folder / "peer"
            binary.rename(peer)
            binary.symlink_to(peer)
            with self.assertRaises(ValueError):
                ace.pinned(folder)
            binary.unlink()
            os.link(peer, binary)
            with self.assertRaises(ValueError):
                ace.pinned(folder)
            alias = folder / "alias"
            alias.symlink_to(folder)
            with self.assertRaises(OSError):
                ace.pinned(alias)

    def test_controls_and_failed_proof_are_not_cached(self):
        for value in (float("nan"), float("inf"), -61, 1, None, False):
            with self.assertRaises(ValueError):
                ace.settings(value)
        host = mock.Mock(identity={"test": True}, calls=0)
        cache = ace.ExactCache(host)
        host.run.side_effect = [bytes(4), struct.pack("<f", -0.0)]
        with self.assertRaisesRegex(ValueError, "Independent ACE instance mismatch"):
            cache.render(bytes(4), -24, {})
        self.assertEqual(cache.entries, {})
        host.run.side_effect = [bytes(4), bytes(4), struct.pack("<f", -0.0)]
        with self.assertRaisesRegex(ValueError, "ACE continuous pass mismatch"):
            cache.render(bytes(4), -24, {})
        self.assertEqual(cache.entries, {})
        self.assertEqual(ace.compare(bytes(4), struct.pack("<f", -0.0))["mismatched_samples"], 1)


class NativeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if PACKAGE is None:
            raise unittest.SkipTest("Specify --package DAW-Lab-Linux-61 for real ACE checks")
        scope = ace.isolated_host(PACKAGE)
        cls.host = scope.__enter__()
        cls.addClassCleanup(scope.__exit__, None, None, None)

    def test_native_fresh_controls_and_invalid_ports(self):
        pcm = struct.pack("<257f", *([0.75] * 257))
        before = self.host.calls
        output = self.host.run(pcm, ace.settings(-24))
        self.assertEqual(self.host.calls - before, 3)
        samples = memoryview(output).cast("f")
        self.assertGreater(samples[0], samples[-1])
        self.assertGreater(samples[-1], 0)
        self.assertFalse(self.host.identity["sidechain"] or self.host.identity["lv2_state"])
        with self.assertRaisesRegex(ValueError, "Unsupported ACE settings"):
            self.host.run(pcm, struct.pack("<6f", 3, 280, 1, 21, -24, 0))
        with self.assertRaises(ValueError):
            self.host.run(pcm[:-1], ace.settings(-24))
        with self.assertRaises(ValueError):
            self.host.run(struct.pack("<f", float("nan")), ace.settings(-24))

    def test_native_byte_and_parameter_keys_no_calls_on_hit(self):
        cache = ace.ExactCache(self.host)
        data = struct.pack("<129f", *([0.5] * 129))
        original = {}
        output = cache.render(data, -24, original)
        self.assertEqual((original["render_calls"], original["proof_calls"]), (2, 2))
        hit = {}
        with mock.patch.object(self.host, "run", side_effect=AssertionError("Hit launched LV2")):
            self.assertEqual(cache.render(data, -24.0, hit), output)
        self.assertEqual((hit["cache"], hit["reused_blocks"], hit["proof_calls"]), ("hit", 2, 0))
        changed = {}
        self.assertNotEqual(cache.render(data, -15, changed), output)
        self.assertNotEqual(original["key"], changed["key"])
        altered = {}
        cache.render(data[:-4] + struct.pack("<I", 0x3f000001), -24, altered)
        self.assertEqual(altered["cache"], "miss")
        self.assertNotEqual(original["key"], altered["key"])
        key = original["key"]
        identity, pcm, wet, proof = cache.entries[key]
        cache.entries[key] = (identity, pcm, bytes(len(wet)), proof)
        with self.assertRaisesRegex(ValueError, "Unverified cache match"):
            cache.render(data, -24, {})

    def test_whole_take_replay_and_wrong_splice(self):
        report = {}
        with mock.patch.object(self.host, "run", wraps=self.host.run) as called:
            files = ace.experiment(self.host, report)
        self.assertEqual(called.call_count, 14)
        self.assertEqual((report["hits"], report["misses"], report["instances"]), (4, 4, 14))
        self.assertEqual((report["render_calls"], report["proof_calls"], report["negative_control_calls"]),
                         (1664, 1664, 680))
        self.assertEqual(report["continuous_calls"], 4)
        self.assertEqual(report["all_lv2_calls"], 4012)
        rows = {r["name"]: r for r in report["cases"]}
        self.assertEqual(len(files), 8)
        for name, row in rows.items():
            self.assertEqual(row["proof"]["compared_samples"], 53141)
            self.assertEqual(row["proof"]["mismatched_samples"], 0)
            self.assertEqual(row["proof"]["max_abs_error"], 0)
            self.assertEqual(row["proof"]["rms_error"], 0)
            if name in ("repeat", "parameter-repeat", "shift-repeat", "restore"):
                self.assertEqual(row["cache"], "hit")
                self.assertEqual(row["continuous_calls"], 0)
                self.assertEqual(row["region_blocks"] + row["mix_blocks"] + row["filter_blocks"] +
                                 row["filter_proof_blocks"] + row["render_calls"] + row["proof_calls"], 0)
                self.assertEqual(row["reused_blocks"], 416)
                continue
            self.assertEqual((row["render_calls"], row["proof_calls"]), (416, 416))
            self.assertEqual(row["continuous_calls"], 1)
            self.assertEqual(row["proof"], row["continuous"])
            fmt, actual = parse_wav(files[name + "-ace.wav"])
            self.assertEqual(fmt, (48000, 1))
            self.assertEqual(ace.sha(actual), row["proof"]["reference_sha256"])
            self.assertNotEqual(files[name + "-input.wav"], files[name + "-ace.wav"])
        for name, blocks, stop in (("shift", 27, 103), ("replace", 25, 102)):
            self.assertEqual(rows[name]["filter_blocks"], blocks)
            bad = rows[name]["unsafe"]
            self.assertEqual(bad["changed_input_range"], [76, stop])
            self.assertEqual(bad["identical_suffix_input_blocks"], 416 - stop)
            self.assertGreater(bad["reset_at_edit"]["mismatched_samples"], 0)
            self.assertGreaterEqual(bad["reuse_old_suffix"]["first_mismatch"], 128 * stop)
            self.assertGreater(bad["reuse_old_suffix"]["mismatched_samples"], 0)
        self.assertEqual(rows["parameter"]["filter_blocks"], 0)
        self.assertEqual(rows["initial"]["input_sha256"], rows["parameter"]["input_sha256"])
        self.assertNotEqual(rows["initial"]["key"], rows["parameter"]["key"])
        self.assertEqual(rows["initial"]["key"], rows["restore"]["key"])
        self.assertEqual(rows["initial"]["proof"], rows["restore"]["proof"])


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--package", type=Path, required=True)
    parsed, args = cli.parse_known_args()
    PACKAGE = parsed.package
    unittest.main(argv=[sys.argv[0], *args])
