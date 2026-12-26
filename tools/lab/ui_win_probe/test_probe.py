#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Static negative controls and native tests; no Windows or X11 execution."""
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
        cls.info = api["build"](cls.root)
        cls.data = (cls.root / "ClickProbe.dll").read_bytes()
        cls.pe = struct.unpack_from("<I", cls.data, 60)[0]
        cls.directory = cls.pe + 24 + 112

    def test_build(self):
        self.assertEqual(self.info, json.loads((self.root / "index.json").read_bytes()))
        self.assertEqual(self.info["identical_builds"], 2)
        self.assertFalse(self.info["windows_executed"] or self.info["xhost_executed"])
        self.assertEqual(self.info["exports"], ["VSTPluginMain"])
        self.assertEqual(set(self.info["imports"]), {"GDI32.dll", "USER32.dll"})
        self.assertEqual(sum(map(len, self.info["imports"].values())), 24)
        self.assertFalse((self.root / "ClickProbe.dll").stat().st_mode & 0o111)
        self.assertTrue((self.root / "xhost").is_file())
        with self.assertRaises(FileExistsError):
            api["build"](self.root)

    def test_headers(self):
        for where in (self.pe, self.pe + 4, self.pe + 8, self.pe + 24, self.pe + 40,
                      self.directory + 9 * 8, self.directory + 13 * 8):
            with self.subTest(offset=where), self.assertRaises(ValueError):
                copy = bytearray(self.data)
                copy[where] ^= 1
                api["inspect"](copy)
        for size in (0, 63, 512, len(self.data) // 2):
            with self.subTest(size=size), self.assertRaises(ValueError):
                api["inspect"](self.data[:size])

    def test_symbols(self):
        for marker in (b"VSTPluginMain", b"USER32.dll", b"GDI32.dll", b"SetCapture", b"SetFocus", b"SetDCBrushColor"):
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                api["inspect"](self.data.replace(marker, b"X" + marker[1:]))


if __name__ == "__main__":
    unittest.main(verbosity=2)
