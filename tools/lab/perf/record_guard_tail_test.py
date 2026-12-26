#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent controls for the transport model and the last WAV sample."""

import hashlib
import math
from pathlib import Path
import struct
import tempfile
import unittest

from record_guard_tail import durations, timing, verify_files


class Timing(unittest.TestCase):
    def test_first_stop_and_uncompensated_control(self):
        for block, first, last, missing in ((64, 24557, 24685, 96), (128, 24557, 24813, 144),
                                            (256, 24557, 25069, 240), (512, 24813, 25325, 176),
                                            (1024, 25325, 26349, 48)):
            with self.subTest(block=block):
                config, boundary, initial, final = timing("early", block)
                self.assertEqual((config[1], boundary), (first, last))
                old = durations(first, initial, final, False)
                new = durations(last, initial, final, False)
                for role, loss in (("Voice", missing), ("Partner", missing + 17)):
                    self.assertEqual(old[12013, role], 12503 - loss)
                    self.assertEqual(new[12013, role], 12503)
                    self.assertEqual(old[42019, role], new[42019, role])

    def test_one_frame(self):
        plan, safe, cap, final = timing("last", 256)
        self.assertEqual((plan[1], safe), (24813, 25069))
        self.assertEqual(durations(plan[1], cap, final, False),
                         {(12013, "Voice"): 12503, (12013, "Partner"): 12502,
                          (42019, "Voice"): 7911, (42019, "Partner"): 7894})
        self.assertEqual(timing("aligned", 256)[1], 24813)
        self.assertEqual(timing("before", 256)[0][1], 24301)

    def test_frozen_until_next_take(self):
        self.assertEqual(timing("increase", 256)[1:], (24813, (281, 264), (281, 298)))
        self.assertEqual(timing("decrease", 256)[1:], (25069, (281, 298), (281, 264)))
        self.assertEqual(durations(24813, (281, 298), (281, 264), True),
                         {(42019, "Voice"): 7911, (42019, "Partner"): 7928})


class Media(unittest.TestCase):
    def test_last_sample_and_cleanup(self):
        def chunk(name, data):
            return name + struct.pack("<I", len(data)) + data

        def wav(data):
            fmt = struct.pack("<HHIIHHHHI", 65534, 1, 48000, 192000, 4, 32, 22, 32, 0)
            fmt += bytes.fromhex("0300000000001000800000aa00389b71")
            return chunk(b"RIFF", b"WAVE" + chunk(b"fmt ", fmt) +
                         chunk(b"fact", struct.pack("<I", len(data) // 4)) + chunk(b"data", data))

        with tempfile.TemporaryDirectory() as d:
            case = Path(d)
            audio = case / "Base/interchange/Base/audiofiles"
            audio.mkdir(parents=True)
            (case / "Base/dead").mkdir()
            ref = struct.pack("<512f", *(math.sin(i * i * .00035) for i in range(512)))
            (case / "input-1.f32").write_bytes(ref)

            def verify(raw):
                blob = wav(raw)
                (audio / "x.wav").write_bytes(blob)
                verify_files(case, {"1": ("x.wav", 512)}, {"1": hashlib.sha256(blob).hexdigest()})

            verify(ref)
            with self.assertRaisesRegex(ValueError, "PCM mismatch at frame 511"):
                verify(ref[:-1] + bytes([ref[-1] ^ 1]))
            with self.assertRaisesRegex(ValueError, "frame count"):
                verify(ref[:-4])
            (audio / "aborted.wav").touch()
            with self.assertRaisesRegex(ValueError, "WAV inventory"):
                verify(ref)


if __name__ == "__main__":
    unittest.main()
