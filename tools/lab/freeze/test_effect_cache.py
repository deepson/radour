#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Native acceptance for the isolated ACE session baker. One worker build, serial runs."""
import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
import effect_cache as fx
import freeze
import session_cache
from safety import END, TICKS, XML, read_file, seal, wave_pcm


options = None
TAIL = 3171


class Effects(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if options is None:
            raise unittest.SkipTest("Run test_effect_cache.py --build with an explicit trusted build")
        tmp = tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        cls.job = freeze.Job(options.build, Path(tmp.name))

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=self.job.tmp)
        self.addCleanup(tmp.cleanup)
        self.results = Path(tmp.name)
        for module in (fx, session_cache):
            patch = mock.patch.object(module, "TEMP", self.results)
            patch.start()
            self.addCleanup(patch.stop)

    def tearDown(self):
        self.job.unchanged()

    def test_native_routing_rejected_without_dsp(self):
        result = fx.fx_inspect(self.job, 1)
        self.assertEqual(result["frames"], END + 1)
        self.assertEqual(result["backend"], "Dummy")
        self.assertEqual(result["refused"], {"sidechain": "Sidechain, bypass, latency or custom routing",
                                             "detector": "Sidechain detector enabled or automated",
                                             "send": "Routing tap or latency before endpoint"})
        self.assertEqual(list(self.results.iterdir()), [])

    def test_session_prefix_undo_and_stale(self):
        result = fx.fx_bake(self.job, TAIL)
        self.assertEqual((result["freeze_calls"], result["hit_calls"]), (1908, 0))
        self.assertEqual(result["invalidation"], "Stale->Empty")
        self.assertNotEqual(result["key"], result["stale_key"])
        self.assertEqual(result["prefix_pcm"], result["reopened_prefix_pcm"])
        self.assertNotEqual(result["prefix_pcm"], result["full_pcm"])
        self.assertEqual(result["full_pcm"], result["after_pcm"])
        self.assertEqual(result["full_pcm"], result["restored_pcm"])
        self.assertEqual(result["tail_nonzero_frames"], TAIL)
        self.assertEqual((result["frames"], result["compared_samples"]), (121877, 243754))
        self.assertEqual((result["mismatched_samples"], result["max_abs_error"], result["rms_error"]), (0, 0, 0))
        receipt = result["receipt"]
        original = Path(result["original"])
        cached = Path(result["cached"])
        parent = original.parent.parent
        self.assertEqual(json.loads(read_file(parent / "report.json")), result)
        self.assertEqual(fx.fx_recover(receipt, False)["status"], "intact")
        saved = fx.fx_snapshot(original)
        baked = fx.fx_snapshot(cached, baked=True)
        self.assertEqual(seal(saved), result["original_sha256"])
        self.assertEqual(seal(baked), result["cached_sha256"])
        self.assertEqual(saved[XML + ".bak"], self.job.files[XML])
        for path, data in saved.items():
            if data and path != XML:
                self.assertEqual(baked[path], data)
                self.assertFalse((original / path).samefile(cached / path))
        source = ET.fromstring(saved[XML])
        copy = ET.fromstring(baked[XML])
        self.assertEqual(copy.find("Locations/Location").get("end"), f"a{121877 * TICKS}")
        self.assertEqual(len(source.findall("Playlists/Playlist/Region")), 500)
        active = copy.findall("Playlists/Playlist/Region")
        self.assertEqual(len(active), 1)
        self.assertEqual(active[0].get("length"), f"a{121877 * TICKS}@a0")
        for flag in ("fade-in-active", "fade-out-active", "envelope-active"):
            self.assertEqual(active[0].get(flag), "0")
        inserts = fx.FX_TRACK + "/Processor[@type='lv2']"
        self.assertEqual([x.get("unique-id") for x in source.findall(inserts)], fx.FX_URIS)
        self.assertEqual(len(copy.findall(inserts)), 1)
        self.assertEqual(ET.tostring(copy.find(inserts)), ET.tostring(source.findall(inserts)[2]))
        for c, name in enumerate(fx.FX_AUDIO):
            pcm = wave_pcm(baked[name], END + TAIL, 1)
            self.assertTrue(any(pcm[END * 4:]))
            sid = active[0].get(f"source-{c}")
            self.assertEqual(copy.find(f"Sources/Source[@id='{sid}']").get("name"), Path(name).name)
        # Later edits invalidate saved audio but do not prevent non-destructive undo.
        asset = cached / fx.FX_AUDIO[0]
        changed = baked[fx.FX_AUDIO[0]][:-1] + bytes([baked[fx.FX_AUDIO[0]][-1] ^ 1])
        asset.write_bytes(changed)
        with self.assertRaisesRegex(ValueError, "Stale baked"):
            fx.fx_recover(receipt, False)
        roots = set()
        for _ in range(2):
            restored = Path(fx.fx_recover(receipt, True)["restored"])
            self.assertNotIn(restored, roots)
            roots.add(restored)
            self.assertEqual(fx.fx_snapshot(restored), saved)
        self.assertEqual(read_file(asset), changed)
        self.assertEqual(fx.fx_snapshot(original), saved)
        (original / XML).write_bytes(saved[XML].replace(b'symbol="blend" value="0.3', b'symbol="blend" value="0.2'))
        for undo in (False, True):
            with self.assertRaisesRegex(ValueError, "Stale original"):
                fx.fx_recover(receipt, undo)
        (original / XML).write_bytes(saved[XML])
        backup = original / (XML + ".bak")
        real = backup.rename(parent / "saved")
        backup.symlink_to(real)
        with self.assertRaises((ValueError, OSError)):
            fx.fx_recover(receipt, True)
        backup.unlink()
        os.link(real, backup)
        with self.assertRaises((ValueError, OSError)):
            fx.fx_recover(receipt, True)
        (parent / "index.json").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "Changed effect-cache index"):
            fx.fx_recover(receipt, True)

    def test_cancel_during_verification_pass(self):
        stop = 1200
        with mock.patch.object(freeze, "Job", return_value=self.job), contextlib.redirect_stdout(io.StringIO()) as out:
            code = fx.main(["bake", "--build", "unused", "--prefix", fx.FX_PREFIX, "--tail", str(TAIL),
                            "--cancel-after", str(stop)])
        self.assertEqual(code, 130)
        self.assertEqual(json.loads(out.getvalue()), dict(status="cancelled", freeze_calls=stop, result=None))
        self.assertEqual(list(self.results.iterdir()), [])

    def test_invalid_xml_before_reopen(self):
        data = fx.fx_prepare(self.job, TAIL)
        for kind in ("port", "send", "detector", "pin", "automation", "active", "unknown", "latency",
                     "state", "nested", "control", "duplicate-map", "time", "missing", "tail"):
            doc = ET.fromstring(data[XML])
            route = doc.find(fx.FX_TRACK)
            expander, reverb, eq = route.findall("Processor[@type='lv2']")
            if kind == "port":
                ET.SubElement(expander, "SideChain")
            elif kind == "send":
                route.insert(list(route).index(reverb), ET.Element("Processor", type="send"))
            elif kind == "detector":
                for port in expander.findall(".//*[@symbol='sidech']"):
                    port.set("value", "1")
            elif kind == "pin":
                reverb.find("OutputMap-0/Channelmap").set("to", "1")
            elif kind == "automation":
                reverb.find("Automation/AutomationList").set("state", "Play")
            elif kind == "active":
                expander.set("active", "0")
            elif kind == "unknown":
                eq.set("unique-id", "urn:unknown")
            elif kind == "latency":
                reverb.set("user-latency", "32")
            elif kind == "state":
                ET.SubElement(reverb, "ExternalState")
            elif kind == "nested":
                ET.SubElement(expander, "Processor", type="send")
            elif kind == "control":
                reverb.append(reverb.find("Controllable"))
            elif kind == "duplicate-map":
                reverb.append(reverb.find("OutputMap-0"))
            elif kind == "time":
                doc.find("Locations/Location").set("end", "b9750")
            elif kind == "missing":
                route.remove(eq)
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                fx.fx_validate({**data, XML: ET.tostring(doc)}, TAIL + (kind == "tail"))

    def test_one_bit_mismatch_blocks_publication(self):
        real = fx.fx_run_copy

        def changed(job, files, mode, *args):
            report, pcm = real(job, files, mode, *args)
            if mode == "fx-baked":
                pcm = pcm[:-1] + bytes([pcm[-1] ^ 1])
            return report, pcm

        with mock.patch.object(fx, "fx_run_copy", changed), self.assertRaisesRegex(ValueError, "Live EQ"):
            fx.fx_bake(self.job, 48000)
        self.assertEqual(list(self.results.iterdir()), [])

    def test_closed_cli(self):
        args = ["bake", "--build", "unused"]
        valid = ["--prefix", fx.FX_PREFIX, "--tail", str(TAIL)]
        with mock.patch.object(freeze, "Job", side_effect=AssertionError("Unexpected build")), \
                contextlib.redirect_stderr(io.StringIO()):
            for bad in ([], ["--tail", "1"], ["--prefix", "reverb", "--tail", "1"],
                        valid + ["--plugin", "unknown"], valid + ["--session", "/tmp/other"],
                        valid + ["--output", "existing"]):
                with self.assertRaises(SystemExit) as exc:
                    fx.main(args + bad)
                self.assertEqual(exc.exception.code, 2)
            for bad in (["--tail", "0"], ["--tail", "48001"], ["--cancel-after", "-1"],
                        ["--cancel-after", "1909"]):
                self.assertEqual(fx.main(args + valid + bad), 1)
            for token in ("", "../outside", "a" * 32 + "." + "b" * 63):
                self.assertEqual(fx.main(["undo", "--receipt", token]), 1)
        self.assertEqual(list(self.results.iterdir()), [])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", required=True, type=Path)
    options = parser.parse_args()
    unittest.main(argv=[sys.argv[0]], verbosity=2)
