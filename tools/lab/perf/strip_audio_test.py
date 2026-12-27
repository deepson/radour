#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Negative and structural tests for strip_audio.py. No build, client, or audio backend needed."""
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import strip_audio as lab


def chunk(tag, data):
    return struct.pack("<4sI", tag, len(data)) + data + bytes(len(data) & 1)


def riff(*chunks):
    body = b"WAVE" + b"".join(chunks)
    return b"RIFF" + struct.pack("<I", len(body)) + body


def fmt(code=3, extra=b""):
    return chunk(b"fmt ", struct.pack("<HHIIHH", code, 2, 48000, 384000, 8, 32) + extra)


class StripAudioTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.case = Path(temp.name)
        self.out = self.case / "result.wav"
        self.pcm = struct.pack("<4f", 0.125, -0.5, 1.25, 0)
        self.data = chunk(b"data", self.pcm)

    def test_float_sources_and_render_headers(self):
        guid = bytes.fromhex("0300000000001000800000aa00389b71")
        extended = fmt(0xfffe, struct.pack("<HHI", 22, 32, 3) + guid)
        for header in (fmt(), fmt(extra=bytes(2)), extended):
            self.out.write_bytes(riff(header, chunk(b"JUNK", b"x"), chunk(b"fact", struct.pack("<I", 2)), self.data))
            self.assertEqual(lab.wave(self.out, 2), self.pcm)

    def test_reject_broken_container_or_format(self):
        invalid = (
            riff(fmt(), self.data) + b"x", riff(fmt(), self.data, b"x"),
            riff(fmt(), self.data, chunk(b"JUNK", b"x")[:-1]),
            riff(fmt(), self.data, self.data), riff(fmt(), fmt(), self.data),
            riff(self.data), riff(self.data, fmt()), riff(fmt()), riff(fmt(), self.data[:-2]),
            riff(fmt(code=1), self.data), riff(fmt(extra=b"\x01\x00"), self.data),
            riff(fmt(0xfffe, struct.pack("<HHI", 22, 32, 3) + bytes(16)), self.data),
        )
        for payload in invalid:
            with self.subTest(payload=payload), self.assertRaises(ValueError):
                self.out.write_bytes(payload)
                lab.wave(self.out, 2)
        self.out.write_bytes(riff(fmt(), self.data))
        for frames, channels in ((2, 1), (4, 1), (1, 2), (3, 2)):
            with self.assertRaises(ValueError):
                lab.wave(self.out, frames, channels)

    def test_report_single_bit_error_at_exact_frame_and_channel(self):
        bad = bytearray(self.pcm)
        bad[12] ^= 1
        with self.assertRaisesRegex(ValueError, "frame=58 channel=1"):
            lab.compare("ulp", bad, self.pcm, 2, 57)
        with self.assertRaises(ValueError):
            lab.compare("short", self.pcm[:-4], self.pcm, 2, 57)
        for x in (float("inf"), float("nan")):
            invalid = struct.pack("<f", x)
            with self.assertRaises(ValueError):
                lab.compare("non-finite", invalid, invalid, 1, 0)

    def test_zero_sign_accounted_only_on_file_comparison(self):
        negative = struct.pack("<f", -0.0)
        self.assertEqual(lab.compare("ports", negative, bytes(4), 1, 0), 1)
        with self.assertRaisesRegex(ValueError, "signed zero"):
            lab.compare("split", negative, bytes(4), 1, 0, bitwise=True)

    def test_check_boundaries_and_mute(self):
        silence = bytes(lab.FRAMES * 4)
        self.assertEqual(lab.check_signal(Path("muted"), silence, 1), 0)
        with self.assertRaises(ValueError):
            lab.check_signal(Path("direct"), silence, 1)
        frame = struct.pack("<f", 0.5)
        signal = bytes(13 * 4) + frame * 16000 + bytes((lab.FRAMES - 16013) * 4)
        self.assertEqual(lab.check_signal(Path("direct"), signal, 1), 0.5)
        with self.assertRaises(ValueError):
            lab.check_signal(Path("muted"), signal, 1)
        with self.assertRaises(ValueError):
            lab.check_signal(Path("direct"), signal[4:] + bytes(4), 1)
        with self.assertRaises(ValueError):
            lab.check_signal(Path("bypass"), signal, 1)

    def test_seek_must_use_its_own_reference(self):
        # Automation resets to the first value of a new span, so a client
        # returning a cropped timeline cannot pass this comparison.
        full = struct.pack("<2f", .25, -.25) * 100
        expected = struct.pack("<2f", .5, -.5) * 10

        def stale(command, **kwargs):
            output = self.case / "client" / Path(command[-4]).name
            output.write_bytes(riff(fmt(), chunk(b"data", full[20*8:30*8])))
            return subprocess.CompletedProcess(command, 0)

        with patch.object(lab.subprocess, "run", side_effect=stale):
            with self.assertRaisesRegex(ValueError, "frame=20 channel=0"):
                lab.render_client(Path("/test"), self.case, "119", full, 2, {(20, 30): expected})

    def test_automation_client_rejects_signed_zero(self):
        def changed(command, **kwargs):
            result = self.case / "client" / Path(command[-4]).name
            result.write_bytes(riff(fmt(), chunk(b"data", struct.pack("<ff", -0., 0.))))
            return subprocess.CompletedProcess(command, 0)

        with patch.object(lab.subprocess, "run", side_effect=changed):
            with self.assertRaisesRegex(ValueError, "signed zero"):
                lab.render_client(Path("/test"), self.case, "119", bytes(8), 2, {(0, 1): bytes(8)})

    def test_automation_requires_exact_cycle_vectors(self):
        case = self.case / "gain-empty"
        case.mkdir()
        target = case / "edge-gain.f32"
        target.write_bytes(struct.pack("<f", 1.) * (2 * lab.PAGE))
        lab.check_vectors(case, "edge", lab.PAGE + 1)
        for count, value in ((lab.PAGE + 1, 1.), (2 * lab.PAGE, .625), (2 * lab.PAGE, float("nan"))):
            target.write_bytes(struct.pack("<f", value) * count)
            with self.assertRaises(ValueError):
                lab.check_vectors(case, "edge", lab.PAGE + 1)

    def test_automation_refuses_preroll(self):
        case = self.case / "gain-play"
        case.mkdir()

        def misaligned(command, *, stdout, **kwargs):
            stdout.write("TRACK 119\nLATENCY 1024 0 1024 4096\nPASS export\n")
            return subprocess.CompletedProcess(command, 0)

        with patch.object(lab.subprocess, "run", side_effect=misaligned):
            with self.assertRaisesRegex(ValueError, "nonzero export latency"):
                lab.run_stage(self.case, self.case, case, "export")

    def test_active_clip_starts_at_first_frame(self):
        plane = struct.pack("<f", .5) * 16000 + bytes((lab.FRAMES - 16000) * 4)
        self.assertEqual(lab.check_signal(Path("trim-point"), plane, 1), .5)
        with self.assertRaises(ValueError):
            lab.check_signal(Path("trim-point"), bytes(4) + plane[:-4], 1)

    def test_empty_pan_half_uses_native_defaults(self):
        for name, pos, width in (("pan-position", .125, 0.), ("pan-width", .5, -.625), ("pan-empty", .5, 0.)):
            case = self.case / name
            case.mkdir()
            for parameter, value in (("position", pos), ("width", width)):
                (case / f"seek-{parameter}.f32").write_bytes(struct.pack("<f", value) * lab.PAGE)
            lab.check_vectors(case, "seek", 19)
            manual = "width" if name == "pan-position" else "position"
            (case / f"seek-{manual}.f32").write_bytes(struct.pack("<f", .4375) * lab.PAGE)
            with self.assertRaisesRegex(ValueError, "empty Play list"):
                lab.check_vectors(case, "seek", 19)

    def test_pan_vectors_reject_hidden_width_and_bad_position(self):
        case = self.case / "pan-mono"
        case.mkdir()
        pos = case / "edge-position.f32"
        for value in (1.01, -.125, float("nan")):
            pos.write_bytes(struct.pack("<f", value) * lab.PAGE)
            with self.assertRaisesRegex(ValueError, "in-range"):
                lab.check_vectors(case, "edge", 1)
        pos.write_bytes(struct.pack("<f", .5) * lab.PAGE)
        (case / "edge-width.f32").write_bytes(bytes(lab.PAGE * 4))
        with self.assertRaisesRegex(ValueError, "unexpectedly consumed width"):
            lab.check_vectors(case, "edge", 1)

    def test_pan_refusal_requires_clean_exit_and_no_file(self):
        out = self.case / "client"
        out.mkdir()
        (out / "profile").mkdir()
        refused = subprocess.CompletedProcess([], 1, "", "Radour: invalid panner")
        lab.check_refusal(refused, out, "mixed")
        for code, error in ((0, ""), (1, ""), (1, "bwrap: launcher error"), (1, "thread panicked"), (-9, "error")):
            with self.assertRaisesRegex(ValueError, "expected refusal"):
                lab.check_refusal(subprocess.CompletedProcess([], code, "", error), out, "mixed")
        (out / "test.wav.partial").touch()
        with self.assertRaisesRegex(ValueError, "partial"):
            lab.check_refusal(refused, out, "mixed")

    def test_pan_faults_are_distinct(self):
        fixture = b"""<Session><Routes><Route id="119"><Pannable><Automation>
          <AutomationList automation-id="pan-azimuth" state="Play"><events>a0 0.2</events></AutomationList>
          <AutomationList automation-id="pan-width" state="Play"><events>a0 -0.5</events></AutomationList>
          <AutomationList automation-id="pan-elevation" state="Play"/>
          </Automation></Pannable><Processor type="main-outs"><PannerShell bypassed="0"/></Processor>
          </Route></Routes></Session>"""
        observed = {lab.ET.tostring(lab.ET.fromstring(fixture))}
        for fault in lab.PAN_REJECTIONS["pan-pair"]:
            root = lab.ET.fromstring(fixture)
            lab.mutate_pan(root, "119", fault)
            sample = lab.ET.tostring(root)
            self.assertNotIn(sample, observed)
            observed.add(sample)

    def test_client_error_is_not_a_pass(self):
        failed = subprocess.CompletedProcess([], 3, "", "unsupported strip")
        with patch.object(lab.subprocess, "run", return_value=failed):
            with self.assertRaisesRegex(RuntimeError, "unsupported strip"):
                lab.render_client(Path("/test"), self.case, "119", b"", 2)

    def test_client_contract_and_range_coverage(self):
        # A stub verifies runner arguments and byte offsets, not the DSP.
        full = b"".join(struct.pack("<2f", i * 0.125, -i * 0.25) for i in range(lab.FRAMES))
        calls = []

        def stub(command, **kwargs):
            self.assertIn("--unshare-net", command)
            self.assertEqual(command[-8:-5], ["--render-strip", "/session/Base/Base.ardour", "119"])
            self.assertEqual((command[-5], command[-3]), ("--out", "--range"))
            start, end = map(int, command[-2:])
            calls.append((start, end))
            output = self.case / "client" / Path(command[-4]).name
            self.assertFalse(output.exists())
            output.write_bytes(riff(fmt(), chunk(b"data", full[start*8:end*8])))
            return subprocess.CompletedProcess(command, 0)

        with patch.object(lab.subprocess, "run", side_effect=stub):
            count, zeros = lab.render_client(Path("/test"), self.case, "119", full, 2)
        self.assertEqual(calls, [*lab.RANGES, (0, lab.FRAMES)])
        self.assertEqual((count, zeros), (2 * sum(end - start for start, end in calls), 0))


if __name__ == "__main__":
    unittest.main()
