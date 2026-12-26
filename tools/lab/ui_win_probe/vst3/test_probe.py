#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Static negative controls and native tests; no Windows or X11 execution."""
from itertools import product
import json
from pathlib import Path
import runpy
import struct
import tempfile
import unittest

api = runpy.run_path(str(Path(__file__).with_name("build.py")))


class ClickProbe(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name) / "test output"
        cls.info = api["build"](cls.root, observer=True)
        cls.data = (cls.root / "ClickProbe3.vst3").read_bytes()
        cls.pe = struct.unpack_from("<I", cls.data, 60)[0]
        cls.directory = cls.pe + 24 + 112

    def test_build(self):
        self.assertEqual(self.info, json.loads((self.root / "index.json").read_bytes()))
        self.assertTrue(self.info["synthetic_pixels"])
        self.assertEqual(self.info["identical_builds"], 2)
        self.assertFalse(self.info["windows_executed"])
        self.assertEqual(self.info["exports"], ["ExitDll", "GetPluginFactory", "InitDll"])
        self.assertEqual(set(self.info["imports"]), {"GDI32.dll", "USER32.dll", "KERNEL32.dll", "msvcrt.dll"})
        self.assertEqual(sum(map(len, self.info["imports"].values())), 30)
        self.assertFalse((self.root / "ClickProbe3.vst3").stat().st_mode & 0o111)
        with self.assertRaises(FileExistsError):
            api["build"](self.root)

    def test_sequence(self):
        seq = runpy.run_path(str(self.root / "sequence.py"))
        for initial_width, drift, external in product((360, 383), (0, 1), (False, True)):
            wide = initial_width == 383
            frame = seq["Frame"](123, initial_width, 216, 14, 37, 20, 84, 290 if wide else 272,
                                 0x306ea7, 0, 0, 0)
            log = []

            def resized(w):
                nonlocal frame
                frame = frame._replace(width=w, height=324 if w == 540 else 216,
                                       bar=204 if w == 540 else (218 if wide else 204),
                                       pulse=0x306ea7, red=0, mx=0, my=0)

            def send(op, *args):
                nonlocal frame
                if op == "sample":
                    return frame
                if op == "move":
                    frame = frame._replace(x=frame.x+30, y=frame.y+20, left=frame.left+30, top=frame.top+20)
                    return
                if op == "resize":
                    self.assertTrue(external)
                    w = initial_width if frame.width == 540 else 540
                    self.assertEqual(args, (frame.window, frame.width, w))
                    return resized(w)
                left, top, width, x, y = args
                self.assertEqual((op, left, top, width), ("click", frame.left, frame.top, frame.width))
                if (x, y) == (131 if wide else 124, 64):
                    return
                if (x, y) in ((191 if wide else 180, 108), (270, 162)):
                    self.assertFalse(external)
                    w = initial_width if width == 540 else 540
                    return resized(w)
                bar = {(74, 64): 73 if wide else 68, (286, 64): 145 if wide else 136, (429, 228): 408,
                       (111, 228): 306, (74, 152): 218 if wide else 204}[x, y]
                frame = frame._replace(bar=bar, red=25, mx=x+(drift if width == 540 else 0), my=y,
                                       pulse=0xffca30 if frame.pulse == 0x306ea7 else 0x306ea7)

            if drift:
                with self.assertRaisesRegex(RuntimeError, "different point"):
                    seq["exercise"](send, lambda _: None, log.append, external=external)
            else:
                seq["exercise"](send, lambda _: None, log.append, external=external)
                self.assertTrue(len(log) == 11 and log[-1].startswith("PASS"))
                self.assertEqual((frame.width, frame.bar), (initial_width, 218 if wide else 204))

    def test_headers(self):
        for where in (self.pe, self.pe + 4, self.pe + 8, self.pe + 24, self.pe + 40,
                      self.directory + 9 * 8, self.directory + 13 * 8):
            with self.subTest(offset=where), self.assertRaises(ValueError):
                copy = bytearray(self.data)
                copy[where] ^= 1
                api["inspect"](copy)
        for size in (0, 63, 512, len(self.data) // 2, len(self.data)-1):
            with self.subTest(size=size), self.assertRaises(ValueError):
                api["inspect"](self.data[:size])

    def test_symbols(self):
        for marker in (b"InitDll", b"ExitDll", b"GetPluginFactory", b"HeapAlloc", b"msvcrt.dll",
                       b"Lab Click Probe 3", bytes.fromhex("395aac717f32c1489fe48e105bc2c501"),
                       b"USER32.dll", b"GDI32.dll", b"SetCapture", b"SetFocus", b"SetDCBrushColor"):
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                api["inspect"](self.data.replace(marker, b"X" + marker[1:]))


if __name__ == "__main__":
    unittest.main(verbosity=2)
