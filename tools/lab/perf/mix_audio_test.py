#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for the MIX-04 observer. No client, Waf build or audio backend required."""
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

import mix_audio as mix


def encoded(values, channels):
    data = mix.pack(values)
    fmt = struct.pack("<HHIIHH", 3, channels, 48000, 192000 * channels, 4 * channels, 32)
    return (b"RIFF" + struct.pack("<I", len(data) + 36) + b"WAVEfmt \x10\0\0\0" + fmt
            + b"data" + struct.pack("<I", len(data)) + data)


class MixTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)

    def test_rounding_after_each_addition_and_first_port_copy(self):
        self.assertEqual(mix.pack(mix.mix([[-0.]])), mix.pack([-0.]))
        self.assertEqual(mix.mix([[2.**24], [1.], [-2.**24]]), [0.])
        self.assertEqual(mix.mix([[2.**24], [-2.**24], [1.]]), [1.])
        with self.assertRaisesRegex(ValueError, "lengths"):
            mix.mix([[1.], [1., 2.]])

    def test_port_order_with_two_pins_of_one_track(self):
        tracks = {"Zinc": [2.**24, .5], "Amber": [1., -2.**24], "Moss": [0., 1.]}
        normal = mix.feeder(tracks, 2, tracks, True)
        reversed_pins = mix.feeder(tracks, 2, tracks, True, True)
        self.assertEqual(normal[0], 0.)
        self.assertEqual(reversed_pins[0], 1.)
        self.assertEqual(normal[1], reversed_pins[1])
        with self.assertRaisesRegex(ValueError, "did not distinguish"):
            mix.changed("order", normal, normal)

    def test_strict_pcm_counts_zeros_and_numeric_changes(self):
        expected = mix.pack([1., 0., 1., 0.])
        actual = mix.pack([1., -0., 1. + 2.**-23, -0.])
        with self.assertRaisesRegex(ValueError, "changed=1 signed_zero=2 .*frame=4095 channel=1"):
            mix.exact("rounding", actual, expected, 2, 4095)
        with self.assertRaisesRegex(ValueError, "changed=0 signed_zero=1"):
            mix.exact("zero", mix.pack([-0.]), mix.pack([0.]), 1, 0)
        for data in (b"", b"\0", mix.pack([float("nan")]), mix.pack([float("inf")])):
            with self.assertRaises(ValueError):
                mix.exact("invalid", data, data, 1, 0)

    def test_session_copy_preserves_route_ids_and_audio(self):
        source = self.work / "direct"
        other = self.work / "reordered"
        files = source / "Base/interchange/Base/audiofiles"
        files.mkdir(parents=True)
        session = ET.Element("Session", {"version": "7003", "sample-rate": "48000"})
        routes = ET.SubElement(session, "Routes")
        for i, name in enumerate(("Master", *mix.TRACKS)):
            ET.SubElement(routes, "Route", id=str(i + 10), name=name)
            if name != "Master":
                for c in range(1 if name == "Zinc" else 2):
                    (files / f"{name}{c}.wav").write_bytes(encoded([float(i), float(c)], 1))
        ET.ElementTree(session).write(source / "Base/Base.ardour")
        ids, before = mix.session(source)
        mix.reorder(other)
        reordered_ids, after = mix.session(other)
        self.assertEqual(ids, reordered_ids)
        self.assertNotEqual(list(ids), list(reordered_ids))
        self.assertEqual(before, mix.signature(source))
        self.assertNotEqual(before.pop("Base.ardour"), after.pop("Base.ardour"))
        self.assertEqual(before, after)
        (files / "Zinc0.wav").unlink()
        with self.assertRaisesRegex(ValueError, "sources"):
            mix.session(source)

    def test_nonzero_latency_and_wrong_ids_rejected(self):
        ids = {"Master": "26"}
        channels = {"Master": 2, "Master-in": 2}
        log = "OUTPUT seek-Master 26 2 0\nOUTPUT seek-Master-in 26 2 0\nLATENCY 0 0 0\nVOLUME 0 1 1\n"
        mix.check_log(log, "seek", ids, channels)
        for altered in (log + "OUTPUT seek-Master 26 2 0\n", log.replace("26", "27"),
                        log.replace("LATENCY 0", "LATENCY 128"), log.replace("VOLUME 0 1 1", "VOLUME 1 1 0.6875")):
            with self.assertRaisesRegex(ValueError, "unexpected output"):
                mix.check_log(altered, "seek", ids, channels)

    def test_silent_excluded_route_or_mute_leak_fails(self):
        pcm = {name: mix.pack([i, i]) for i, name in enumerate(mix.TRACKS, 1)}
        pcm["Quiet"] = bytes(8)
        pcm["Master"] = pcm["Master-in"] = mix.pack([6., 6.])
        self.assertEqual(mix.check_ports("direct", "seek", pcm), 2)
        for bad in ({"Away": bytes(8)}, {"Quiet": mix.pack([.125, 0.])},
                    {"Master-in": mix.pack([11., 11.])}, {"Master": bytes(8)},
                    {"Away": mix.pack([float("inf"), .5])}):
            with self.assertRaises(ValueError):
                mix.check_ports("direct", "seek", {**pcm, **bad})

    def test_muted_bus_does_not_mute_parallel_dry_path(self):
        pcm = {name: mix.pack([1., 2.]) for name in mix.TRACKS}
        pcm["Quiet"] = pcm["Group"] = bytes(8)
        pcm["Group-in"] = mix.pack([3., 6.])
        pcm["Master-in"] = pcm["Zinc"]
        pcm["Master"] = mix.pack([-.9375, 1.875])
        self.assertEqual(mix.check_ports("muted", "tail", pcm), 4)
        for name, bad in (("Group", pcm["Group-in"]), ("Master-in", bytes(8)), ("Master", bytes(8))):
            with self.assertRaises(ValueError):
                mix.check_ports("muted", "tail", {**pcm, name: bad})

    def test_mono_group_in_both_master_channels(self):
        pcm = {name: mix.pack([1.]) for name in mix.TRACKS}
        pcm["Quiet"] = bytes(4)
        pcm["Group-in"] = mix.pack([3.])
        pcm["Group"] = mix.pack([-2.953125])
        pcm["Master-in"] = pcm["Group"] * 2
        pcm["Master"] = mix.pack([2.7685546875, -2.7685546875])
        self.assertEqual(mix.check_ports("mono", "seek", pcm), 3)
        pcm["Master-in"] = pcm["Group"] + bytes(4)
        with self.assertRaisesRegex(ValueError, "Master-in"):
            mix.check_ports("mono", "seek", pcm)

    def test_repeated_export_and_independent_start_required(self):
        case = self.work / "play"
        spans = {"whole": (0, 3), "again": (0, 3), "seek": (1, 3)}
        logs = dict.fromkeys(spans, "")

        def audio(path, frames, channels):
            return mix.pack([.25] * frames * channels)

        with (patch.object(mix, "RANGES", spans), patch.object(mix, "check_log"),
              patch.object(mix, "check_ports", return_value=0), patch.object(mix.lab, "wave", side_effect=audio)):
            with self.assertRaisesRegex(ValueError, "stale automation"):
                mix.references(case, {}, logs)

            def different(path, frames, channels):
                if path.name == "again-Master.wav":
                    return bytes(4 * frames * channels)
                return audio(path, frames, channels)

            with patch.object(mix.lab, "wave", side_effect=different):
                with self.assertRaisesRegex(ValueError, "reopen Master"):
                    mix.references(case, {}, logs)

    def test_client_output_target_and_half_open_range(self):
        case = self.work / "mono"
        case.mkdir()
        ids = {"Group": "559", "Master": "26"}
        refs = {("Group", 3, 5): mix.pack([1., .5]), ("Master", 4, 5): mix.pack([.75, -.5])}

        def emit(cmd, **kwargs):
            self.assertNotIn(str(case / "whole-Group.wav"), map(str, cmd))
            self.assertEqual(cmd[-8:-6], ["--render-mix", "/session/Base/Base.ardour"])
            self.assertEqual(cmd[-5], "--out")
            self.assertEqual(cmd[-3], "--range")
            path = case / "client" / Path(cmd[-4]).name
            if cmd[-6] == ids["Group"]:
                self.assertEqual(cmd[-2:], ["3", "5"])
                path.write_bytes(encoded([1., .5], 1))
            else:
                self.assertEqual((cmd[-6], *cmd[-2:]), ("26", "4", "5"))
                path.write_bytes(encoded([.75, -.5], 2))
            return subprocess.CompletedProcess(cmd, 0)

        with patch.object(mix.subprocess, "run", side_effect=emit):
            self.assertEqual(mix.render_client("/test", case, ids, refs), 4)

    def test_client_failure_is_fatal(self):
        case = self.work / "bus"
        case.mkdir()
        refs = {("Group", 0, 1): bytes(8)}
        failed = subprocess.CompletedProcess([], 3, "", "unsupported graph")
        with patch.object(mix.subprocess, "run", return_value=failed):
            with self.assertRaisesRegex(RuntimeError, "client exited 3"):
                mix.render_client("/test", case, {"Group": "576"}, refs)


if __name__ == "__main__":
    unittest.main()
