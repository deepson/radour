#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""D5 voice acceptance. All waveforms and edits are generated in private temporary directories."""
import contextlib
import io
import json
import os
from pathlib import Path
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
import voice_cache as vc
from test_wav_cache import floats, signal, tree, wave


BUS = "compress:0.28:0.99,smooth:0.64,comb:521:0.0625"
CUTS = ((103, "lead", 311, 10117, 127, 411), (9809, "word", 353, 3107, 411, 251),
        (12665, "reply", 119, 9991, 251, 257), (27019, "lead", 991, 10021, 233, 147))


def example(path):
    # Independent deterministic, amplitude-modulated synthetic takes, with pauses.
    for name, period in (("lead", 269), ("word", 233), ("reply", 341), ("new", 194)):
        samples = []
        for n in range(12000):
            envelope = min(1.0, max(0.0, (1100 - abs(n % 2600 - 1100)) / 500))
            value = (n % period) / period - 0.5 + ((n * 3) % period) / (5 * period)
            samples.append(envelope * value)
        vc.write_new(path / (name + ".wav"), wave(samples, ext=name == "word"))


def options(path):
    args = []
    for start, name, *cut in CUTS:
        args.extend(("--region", start, path / (name + ".wav"), *cut))
    return (*args, "--bus", BUS, "--block", 128, "--tail", 16101)


def f32(x):
    return struct.unpack("<f", struct.pack("<f", x))[0]


def reference(samples, delay, feedback):
    """Mono scalar reference. No block logic, checkpoints or production DSP functions."""
    peak = filtered = 0.0
    result = []
    for x in samples:
        peak = max(abs(x), peak * 0.99)
        peak = f32(peak if peak >= 2 ** -120 else 0)
        compressed = f32(x if peak <= 0.28 else x * (0.28 / peak))
        filtered = (1 - 0.64) * compressed + 0.64 * filtered
        filtered = f32(filtered if abs(filtered) >= 2 ** -120 else 0)
        echoed = filtered + (result[-delay] * feedback if len(result) >= delay else 0)
        result.append(f32(echoed if abs(echoed) >= 2 ** -120 else 0))
    return floats(result)


def changed_blocks(before, after):
    """Independent oracle on two complete renders of the fixed mono example."""
    def sample(data, pos):
        return data[4 * pos:4 * pos + 4] if pos >= 0 else bytes(4)

    def dependencies(folder):
        env = (folder / "env-01.f32").read_bytes()
        dry = (folder / "dry.f32").read_bytes()
        comp = (folder / "bus-01.f32").read_bytes()
        smooth = (folder / "bus-02.f32").read_bytes()
        wet = signal(folder)
        rows = [[], [], []]
        for n, pos in enumerate(range(0, len(wet) // 4, 128)):
            part = slice(4 * pos, 4 * (pos + 128))
            rows[0].append((dry[part], sample(env, n - 1)))
            rows[1].append((comp[part], sample(smooth, pos - 1)))
            history = b"".join(sample(wet, i - 521) for i in range(pos, min(pos + 128, len(wet) // 4)))
            rows[2].append((smooth[part], history))
        return rows

    return [[i for i, (a, b) in enumerate(zip(x, y)) if a != b]
            for x, y in zip(dependencies(before), dependencies(after))]


class VoiceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="d5-voice-check-", dir="/tmp")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.a, self.b, self.c = (self.root / p for p in ("a", "b", "c"))

    def take(self, name, samples, channels=1):
        path = self.root / (name + ".wav")
        vc.write_new(path, wave(samples, channels=channels))
        return path

    def cli(self, *args, code=0):
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            actual = vc.main(list(map(str, args)))
        report = json.loads(stream.getvalue())
        self.assertEqual(actual, code, report)
        if code:
            self.assertTrue(report["phase"] and report["reason"])
            self.assertFalse(report["published"])
            self.assertFalse(list(self.root.glob(".d5-stage-*")))
        else:
            self.assertEqual(report["status"], "ok")
            if report.get("stages"):
                self.assertEqual(report["dsp_blocks"] + report["reused_dsp_blocks"], report["total_dsp_blocks"])
                self.assertEqual(sum(r["processed_blocks"] for r in report["stages"]), report["dsp_blocks"])
        return report

    def verify(self, path, revision):
        info = self.cli("verify", "--base", path, "--expect", revision)
        self.assertTrue(info["bit_exact"] and info["inputs_rechecked"])
        self.assertEqual(info["mismatched_samples"], 0)
        self.assertEqual(info["compared_samples"], len(signal(path)) // 4)
        self.assertEqual(info["continuous_calls"], len(info["stages"]))
        self.assertEqual(info["different_files"], [])
        return info

    def test_move_and_replace_one_overlapping_word(self):
        example(self.root)
        prospect = self.cli("inspect", *options(self.root))
        self.assertTrue(prospect["eligible"])
        self.assertEqual(prospect["dsp_blocks"], 0)
        first = self.cli("bake", *options(self.root), "--dest", self.a)
        self.assertTrue(first["tail_nonzero"])
        self.assertFalse(first["state_at_cut"])
        self.assertEqual((first["frames"], first["dsp_blocks"]), (53141, 1248))
        frozen = tree(self.a)
        for dest, edit in ((self.b, ("--move", 2, 9946)), (self.c, ("--replace", 2, self.root / "new.wav"))):
            with mock.patch.object(vc, "run_block", wraps=vc.run_block) as dsp:
                report = self.cli("edit", "--base", self.a, "--expect", first["revision"], "--dest", dest, *edit)
            self.assertEqual(report["dsp_blocks"], dsp.call_count)
            self.assertLess(report["dsp_blocks"], first["dsp_blocks"] // 2)
            self.assertEqual(report["region_blocks"], 0 if dest == self.b else 25)
            self.assertTrue(report["tail_nonzero"])
            self.assertFalse(report["state_at_cut"])
            self.assertEqual(frozen, tree(self.a))
            self.verify(dest, report["revision"])
            dry = memoryview((dest / "dry.f32").read_bytes()).cast("f")
            self.assertEqual(signal(dest), reference(dry, 521, 0.0625))
            required = changed_blocks(self.a, dest)
            self.assertEqual([len(indices) for indices in required],
                             [s["processed_blocks"] for s in report["stages"]])
            self.assertEqual(sum(map(len, required)), report["dsp_blocks"])
            for i, stage in enumerate(report["stages"]):
                indices = [n for lo, hi in stage["processed_ranges"] for n in range(lo, hi)]
                self.assertEqual(indices, required[i][:len(indices)])
                mask = bytearray(report["timeline_blocks"])
                for n in required[i]:
                    mask[n] = 1
                self.assertEqual(stage["mask_sha256"], vc.sha(mask))
            self.assertNotEqual(signal(dest), signal(self.a))
            self.assertEqual(signal(dest)[:9809 * 4], signal(self.a)[:9809 * 4])
            self.assertEqual(signal(dest)[30000 * 4:], signal(self.a)[30000 * 4:])

    def test_hidden_envelope_changes_next_line_through_silence(self):
        values = [0.0] * 224
        values[31], values[100], values[128] = 1.0, 0.2, 1.0
        loud = self.take("loud", values)
        values[31] = 0.5
        quiet = self.take("quiet", values)
        self.cli("bake", "--region", 0, loud, 0, 224, 0, 0, "--bus", "compress:0.25:0.999",
                 "--block", 32, "--tail", 0, "--dest", self.a)
        report = self.cli("edit", "--base", self.a, "--replace", 1, quiet, "--dest", self.b)
        self.assertEqual(signal(self.a)[:400], signal(self.b)[:400])
        self.assertNotEqual(signal(self.a)[400:404], signal(self.b)[400:404])
        self.assertEqual(report["stages"][0]["processed_ranges"], [[0, 5]])
        self.assertEqual(report["stages"][0]["reasons"]["state"], 4)
        self.assertEqual(report["mix_blocks"], 1)
        self.verify(self.b, report["revision"])

    def test_sparse_feedback_reappears_after_clean_blocks(self):
        impulse = self.take("hit", [1])
        edited = self.take("softer", [0.5])
        self.cli("bake", "--region", 0, impulse, 0, 1, 0, 0, "--tail", 319,
                 "--bus", "comb:96:-0.5", "--block", 32, "--dest", self.a)
        result = self.cli("edit", "--base", self.a, "--replace", 1, edited, "--dest", self.b)
        self.assertEqual(result["dsp_blocks"], 4)
        self.assertEqual(result["reused_dsp_blocks"], 6)
        self.assertTrue(result["state_at_cut"] and result["tail_nonzero"])
        self.assertEqual(result["stages"][0]["processed_ranges"], [[0, 1], [3, 4], [6, 7], [9, 10]])
        expected = [0.0] * 320
        expected[::96] = [0.5, -0.25, 0.125, -0.0625]
        self.assertEqual(signal(self.b), floats(expected))
        self.verify(self.b, result["revision"])

    def test_half_open_bounds_fade_endpoints_and_crossfade(self):
        src = self.take("left", [9] + [1] * 8 + [9])
        other = self.take("right", [0.5] * 8)
        self.cli("bake", "--region", 2, src, 1, 8, 3, 3, "--region", 7, other, 0, 8, 3, 3,
                 "--tail", 3, "--bus", "smooth:0.5", "--dest", self.a)
        dry = [0, 0, 0, 0.5, 1, 1, 1, 1, 0.75, 0.5, 0.5, 0.5, 0.5, 0.25, 0, 0, 0, 0]
        self.assertEqual((self.a / "dry.f32").read_bytes(), floats(dry))
        expected, y = [], 0.0
        for x in dry:
            y = f32(0.5 * (x + y))
            expected.append(y)
        self.assertEqual(signal(self.a), floats(expected))
        report = self.cli("edit", "--base", self.a, "--trim", 1, 2, 7, "--fade", 1, 2, 2, "--dest", self.b)
        self.verify(self.b, report["revision"])
        self.cli("undo", "--base", self.b, "--dest", self.c)
        self.assertEqual(tree(self.a), tree(self.c))

    def test_changed_bytes_outside_selection_and_full_hit(self):
        wav = self.take("one", [0.0] * 8 + [0.5] * 160)
        extra = self.take("extra", [1.0] * 8 + [0.5] * 160)
        self.cli("bake", "--region", 3, wav, 8, 160, 37, 39, "--bus", BUS, "--tail", 611, "--dest", self.a)
        with mock.patch.object(vc, "run_block", side_effect=AssertionError("Unexpected DSP")), \
                mock.patch.object(vc, "mix_block", side_effect=AssertionError("Unexpected sum")), \
                mock.patch.object(vc, "memory", side_effect=AssertionError("Unexpected checkpoint lookup")), \
                mock.patch.object(vc, "contribution", side_effect=AssertionError("Unexpected voice lookup")), \
                mock.patch.object(vc, "fade_block", side_effect=AssertionError("Unexpected fade")):
            self.cli("edit", "--base", self.a, "--dest", self.b)
            result = self.cli("edit", "--base", self.a, "--replace", 1, extra, "--dest", self.c)
        self.assertEqual(tree(self.a), tree(self.b))
        self.assertEqual(result["dsp_blocks"], 0)
        self.assertEqual(signal(self.a), signal(self.c))
        self.assertNotEqual(tree(self.a), tree(self.c))
        self.verify(self.c, result["revision"])


    def test_stereo_remainder_boundary_and_size_invariance(self):
        take = self.take("impulses", [0.0, 0.0] * 63 + [1.0, -0.5] + [0.0, 0.0] * 64, 2)
        for delay in (1, 31, 32, 63, 64, 65, 257):
            previous = None
            for block in (32, 64, 512):
                folder = self.root / f"{delay}-{block}"
                result = self.cli("bake", "--region", 0, take, 0, 128, 0, 0, "--block", block, "--tail", 407,
                                  "--bus", f"compress:0.6:0.99,smooth:0.45,comb:{delay}:-0.125", "--dest", folder)
                if previous:
                    self.assertEqual(previous, signal(folder))
                previous = signal(folder)
                check = self.verify(folder, result["revision"])
                self.assertEqual(check["compared_samples"], 1070)
                moved = self.root / f"moved-{delay}-{block}"
                info = self.cli("edit", "--base", folder, "--move", 1, 1, "--dest", moved)
                self.verify(moved, info["revision"])

    def test_cutoff_extension_and_bus_change_preserve_prefix(self):
        take = self.take("click", [0.5])
        self.cli("bake", "--region", 0, take, 0, 1, 0, 0, "--block", 32, "--tail", 63,
                 "--bus", BUS, "--dest", self.a)
        extended = self.cli("edit", "--base", self.a, "--tail", 99, "--dest", self.b)
        self.assertEqual(extended["reused_dsp_blocks"], 6)
        self.assertEqual(signal(self.b)[:64 * 4], signal(self.a))
        self.verify(self.b, extended["revision"])
        altered = self.cli("edit", "--base", self.b, "--bus", "compress:0.28:0.99,smooth:0.64,comb:3:0.25",
                           "--dest", self.c)
        self.assertEqual([s["processed_blocks"] for s in altered["stages"]], [0, 0, 4])
        self.verify(self.c, altered["revision"])

    def test_repeated_edits_compare_full_checkpoints(self):
        rng = random.Random(1471)
        takes = [self.take(str(n), [rng.randint(-15, 15) / 16 for _ in range(600)]) for n in range(3)]
        self.cli("bake", "--region", 3, takes[0], 4, 311, 7, 9, "--region", 250, takes[1], 40, 267, 9, 0,
                 "--block", 32, "--tail", 201, "--bus", BUS, "--dest", self.a)
        base = self.a
        for n in range(16):
            index = rng.randint(1, 2)
            dest = self.root / f"next-{n}"
            info = self.cli("edit", "--base", base, "--dest", dest, "--move", index, rng.randint(0, 500),
                            "--replace", index, rng.choice(takes), "--trim", index, rng.randint(0, 100),
                            rng.randint(120, 480), "--fade", index, rng.randint(2, 50), rng.randint(2, 50),
                            "--bus", rng.choice((BUS, "smooth:0.3", "comb:33:-0.5,compress:0.3:0.8",
                                                 "compress:0.2:0.7,compress:0.5:0.9,comb:9:0.45")),
                            "--tail", rng.randint(0, 500))
            self.verify(dest, info["revision"])
            base = dest

    def test_restore_and_undo_after_relocation(self):
        take = self.take("one", [0.25] * 200)
        other = self.take("two", [0.125] * 200)
        original = take.read_bytes()
        first = self.cli("bake", "--region", 27, take, 16, 160, 30, 50, "--tail", 129, "--bus", BUS,
                         "--dest", self.a)
        self.cli("edit", "--base", self.a, "--replace", 1, other, "--dest", self.b)
        before = tree(self.a)
        self.b.rename(self.c)
        take.unlink()
        other.unlink()
        shutil.rmtree(self.a)
        undo = self.cli("undo", "--base", self.c, "--dest", self.a)
        self.assertEqual(undo["revision"], first["revision"])
        self.assertEqual(before, tree(self.a))
        self.cli("restore", "--base", self.c, "--revision", 1, "--dest", self.b)
        self.assertEqual((self.b / "take-01.wav").read_bytes(), original)
        self.assertEqual(json.loads((self.b / "recipe.json").read_bytes())["regions"][0]["offset"], 16)

    def test_forged_checkpoint_and_manifest_hashes(self):
        take = self.take("first", [0.5] * 257)
        info = self.cli("bake", "--region", 0, take, 0, 257, 3, 0, "--tail", 32, "--bus", BUS, "--dest", self.a)
        member = self.a / "env-01.f32"
        member.write_bytes(bytes(member.stat().st_size))
        report = self.cli("edit", "--base", self.a, "--dest", self.b, code=1)
        self.assertEqual((report["phase"], report["member"]), ("cache", member.name))
        manifest = self.a / "manifest.json"
        doc = json.loads(manifest.read_bytes())
        doc.pop("revision")
        doc["sha256"][member.name] = vc.sha(member.read_bytes())
        manifest.write_bytes(vc.encode(dict(doc, revision=vc.sha(vc.encode(doc)))))
        self.cli("edit", "--base", self.a, "--expect", info["revision"], "--dest", self.b, code=1)
        verify = self.cli("verify", "--base", self.a, code=1)
        self.assertEqual(verify["mismatched_samples"], 0)
        self.assertIn(member.name, verify["different_files"])
        self.assertFalse(self.b.exists())

    def test_reject_unsafe_paths_parameters_cut_and_formats(self):
        wav = self.take("ok", [0.5] * 64)
        alias = self.root / "alias.wav"
        alias.symlink_to(wav)
        directory = self.root / "link"
        directory.symlink_to(self.root)
        for path in (alias, directory / "ok.wav"):
            self.cli("bake", "--region", 0, path, 0, 64, 0, 0, "--tail", 0, "--bus", BUS, "--dest", self.a, code=1)
        for cut in ((-1, 64, 0, 0), (0, 0, 0, 0), (0, 64, 1, 0), (13, 52, 4, 0), (0, 64, 33, 32)):
            self.cli("inspect", "--region", 0, wav, *cut, "--tail", 10, "--bus", BUS, code=1)
        for bad in ("send", "unknown", "lv2:x", "smooth:1", "comb:0:1", "comb:1:1", "compress:1:nan"):
            self.cli("inspect", "--region", 0, wav, 0, 64, 0, 0, "--tail", 0, "--bus", bad, code=1)
        self.cli("inspect", "--region", 0, wav, 0, 64, 0, 0, "--bus", BUS, code=2)
        self.cli("bake", "--region", 0, wav, 0, 64, 0, 0, "--tail", 3, "--bus", BUS, "--dest", self.a)
        self.cli("edit", "--base", self.a, "--dest", self.a / "inner", code=1)
        self.cli("edit", "--base", self.a, "--dest", directory / "out", code=1)
        self.cli("edit", "--base", self.a, "--move", 1, 2, "--move", 1, 5, "--dest", self.b, code=1)
        self.cli("edit", "--base", self.a, "--replace", 1, self.take("stereo", [0.1] * 128, 2),
                 "--dest", self.b, code=1)
        peer = self.root / "hardlink"
        os.link(self.a / "dry.f32", peer)
        self.cli("edit", "--base", self.a, "--dest", self.b, code=1)
        peer.unlink()
        (self.a / "unexpected").write_bytes(b"extra")
        self.cli("verify", "--base", self.a, code=1)
        self.assertFalse(self.b.exists())

    def test_interrupt_short_write_and_overflow_publish_nothing(self):
        wav = self.take("tiny", [0.5] * 64)
        args = ("bake", "--region", 0, wav, 0, 64, 0, 0, "--tail", 7, "--bus", BUS, "--dest", self.a)
        with mock.patch.object(vc, "run_block", side_effect=KeyboardInterrupt):
            report = self.cli(*args, code=130)
            self.assertEqual(report["phase"], "bus")
        with mock.patch.object(os, "write", return_value=2):
            self.cli(*args, code=1)
        self.assertFalse(self.a.exists())
        extreme = self.take("large", [3e38] * 4)
        self.cli("bake", "--region", 0, extreme, 0, 4, 0, 0, "--tail", 0, "--bus", "comb:1:0.9",
                 "--dest", self.a, code=1)
        self.assertFalse(self.a.exists())
        self.cli(*args)
        before = tree(self.a)
        self.cli(*args, code=1)
        self.assertEqual(tree(self.a), before)

    def test_standalone_after_move_in_isolation(self):
        path = self.root / "d5-voice"
        self.cli("standalone", "--dest", path)
        profile = self.root / "moved"
        profile.mkdir()
        app = profile / "voice"
        path.rename(app)
        source = self.take("voice", [0.0] * 63 + [0.5])

        def invoke(*args):
            run = subprocess.run([app, *map(str, args)], cwd=profile, capture_output=True,
                                 env={"HOME": str(profile), "PATH": "", "LANG": "C"})
            self.assertEqual(run.returncode, 0, run)
            self.assertFalse(run.stderr)
            return json.loads(run.stdout)

        invoke("bake", "--region", 19, source, 0, 64, 3, 0, "--tail", 3000, "--bus", BUS, "--dest", self.a)
        invoke("edit", "--base", self.a, "--move", 1, 22, "--dest", self.b)
        self.assertTrue(invoke("verify", "--base", self.b)["bit_exact"])
        self.assertEqual(list(profile.iterdir()), [app])


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--example":
        folder = Path(sys.argv[2]).absolute()
        folder.mkdir(mode=0o700)
        example(folder)
    else:
        unittest.main()
