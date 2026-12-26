#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Only self-generated WAV files, no host, audio devices or existing media."""
import contextlib
import io
import json
import math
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
import wav_cache as d5


def floats(values):
    return struct.pack(f"<{len(values)}f", *values)


def wave(values, channels=1, rate=48000, ext=False, note=b"D5!"):
    """Build fixtures separately from the production writer, with an odd-length padded chunk."""
    def block(tag, data):
        return tag + struct.pack("<I", len(data)) + data + bytes(len(data) % 2)

    spec = struct.pack("<HHIIHH", 65534 if ext else 3, channels, rate, rate * 4 * channels, 4 * channels, 32)
    if ext:
        spec += struct.pack("<HHI", 22, 32, 3 if channels == 2 else 4)
        spec += bytes.fromhex("0300000000001000800000aa00389b71")
    else:
        spec += bytes(2)
    chunks = block(b"fmt ", spec) + block(b"JUNK", note) + block(b"fact", struct.pack("<I", len(values) // channels))
    chunks += block(b"data", floats(values))
    return b"RIFF" + struct.pack("<I", 4 + len(chunks)) + b"WAVE" + chunks


def tree(path):
    return {f.name: f.read_bytes() for f in path.iterdir()}


def signal(path):
    raw = (path / "mix.wav").read_bytes()
    assert raw[48:52] == b"data" and len(raw) == 56 + struct.unpack_from("<I", raw, 52)[0]
    return raw[56:]


def example(path):
    for name, samples in (("hit", [0] * 7 + [1]), ("edit", [0] * 7 + [0.5]),
                          ("voice", [0.25] * 8), ("silence", [0] * 12)):
        d5.write_new(path / (name + ".wav"), wave(samples, ext=name == "voice"))


def stereo_example(path):
    tone = [0.25 * math.sin(math.tau * hz * n / 48000) for n in range(12000) for hz in (197, 271)]
    d5.write_new(path / "stereo.wav", wave(tone, 2, ext=True))
    tone[-2] += 0.5  # edit one left-channel sample at the boundary
    d5.write_new(path / "stereo-edit.wav", wave(tone, 2, ext=True))


class WavCache(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="d5-wav-test-", dir="/tmp")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        example(self.root)
        self.hit = self.root / "hit.wav"
        self.edit = self.root / "edit.wav"
        self.clips = ("--clip", 2, self.hit, "gain:0.5,echo:4:0.5,clip:0.75",
                      "--clip", 9, self.root / "voice.wav", "gain:0.5",
                      "--clip", 13, self.root / "silence.wav", "dry")
        self.a, self.b = self.root / "first", self.root / "second"

    def cli(self, *args, code=0):
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            actual = d5.main(list(map(str, args)))
        report = json.loads(stdout.getvalue())
        self.assertEqual(actual, code, report)
        if code:
            self.assertTrue(report["phase"] and report["reason"])
            self.assertFalse(report["published"])
            self.assertNotEqual(report["status"], "ok")
            self.assertFalse(list(self.root.glob(".d5-stage-*")))
        else:
            self.assertEqual(report["status"], "ok")
        return report

    def bake(self):
        return self.cli("bake", *self.clips, "--dest", self.a)

    def verify(self, path, revision):
        check = self.cli("verify", "--base", path, "--expect", revision)
        self.assertTrue(check["bit_exact"] and check["inputs_rechecked"])
        self.assertEqual(check["compared_samples"], len(signal(path)) // 4)
        self.assertEqual(check["mix_mismatch"]["frames"], 0)
        self.assertEqual((check["mismatched_samples"], check["max_abs_error"], check["rms_error"]), (0, 0, 0))

    def test_impulse_tail_overlapping_silence_and_hit(self):
        initial = tree(self.root)
        prospect = self.cli("inspect", *self.clips)
        self.assertEqual(tree(self.root), initial)
        self.assertEqual((prospect["frames"], prospect["dsp_frames"]), (25, 0))
        baked = self.bake()
        self.assertEqual((baked["dsp_frames"], baked["mix"]["processed"]["frames"]), (40, 25))
        expected = [0.0] * 25
        expected[9:17] = [0.125] * 8
        expected[9], expected[13] = 0.625, 0.375
        self.assertEqual(signal(self.a), floats(expected))
        self.verify(self.a, baked["revision"])
        with mock.patch.object(d5, "stage", side_effect=AssertionError("Unexpected DSP")), \
                mock.patch.object(d5, "mix", side_effect=AssertionError("Unexpected mix")):
            hit = self.cli("edit", "--base", self.a, "--dest", self.b)
        self.assertEqual((hit["dsp_frames"], hit["mix"]["processed"]["frames"]), (0, 0))
        self.assertEqual((hit["reused_stage_frames"], hit["mix"]["reused_frames"]), (40, 25))
        self.assertEqual(hit["revision"], baked["revision"])
        self.assertEqual(tree(self.a), tree(self.b))
        for name, data in initial.items():
            self.assertEqual((self.root / name).read_bytes(), data)

    def test_single_sample_locality_and_undo_after_relocation(self):
        base = self.bake()
        first = tree(self.a)
        report = self.cli("edit", "--base", self.a, "--dest", self.b, "--expect", base["revision"],
                          "--replace", 1, self.edit)
        self.assertEqual(tree(self.a), first)
        self.assertEqual((report["dsp_frames"], report["reused_stage_frames"]), (5, 35))
        self.assertEqual(report["mix"]["processed"]["ranges"], [[9, 10], [13, 14]])
        self.assertEqual([s["processed"]["frames"] for s in report["clips"][0]["stages"]], [1, 2, 2])
        self.assertEqual(report["clips"][1]["stages"][0]["reason"], "hit")
        now = tree(self.b)
        self.assertEqual(first["clip-02-stage-01.f32"], now["clip-02-stage-01.f32"])
        before, after = signal(self.a), signal(self.b)
        for i in range(25):
            chunk = slice(i * 4, i * 4 + 4)
            self.assertEqual(after[chunk], {9: floats([0.375]), 13: floats([0.25])}.get(i, before[chunk]))
        self.assertEqual(report["mix"]["reused_pcm_sha256"], d5.sha(before[:36] + before[40:52] + before[56:]))
        self.assertEqual(report["mix"]["reused_frames"], 23)
        relocated = self.root / "moved"
        self.b.rename(relocated)
        shutil.rmtree(self.a)
        for wav in self.root.glob("*.wav"):
            wav.unlink()
        self.verify(relocated, report["revision"])
        undo = self.cli("undo", "--base", relocated, "--dest", self.a)
        self.assertEqual(tree(self.a), first)
        self.assertEqual(undo["revision"], base["revision"])
        self.cli("undo", "--base", self.a, "--dest", self.b, code=1)
        for number, value in ((1, 1), (2, 0.5)):
            dest = self.root / str(number)
            self.cli("restore", "--base", relocated, "--revision", number, "--dest", dest)
            self.assertEqual((dest / "clip-01.wav").read_bytes(), wave([0] * 7 + [value]))
            self.assertEqual((dest / "clip-02.wav").read_bytes(), wave([0.25] * 8, ext=True))
            self.assertEqual(json.loads((dest / "recipe.json").read_bytes())["clips"][0]["start"], 2)

    def test_chain_preserves_prefix_and_unchanged_neighbours(self):
        self.bake()
        report = self.cli("edit", "--base", self.a, "--dest", self.b,
                          "--chain", 1, "gain:0.5,echo:4:0.5,clip:0.375")
        self.assertEqual([s["reason"] for s in report["clips"][0]["stages"]], ["hit", "hit", "effect-change"])
        self.assertEqual(report["dsp_frames"], 12)
        self.assertEqual(report["mix"]["processed"]["ranges"], [[9, 10]])
        self.assertEqual(signal(self.b), signal(self.a)[:36] + floats([0.5]) + signal(self.a)[40:])
        self.verify(self.b, report["revision"])
        for name in ("clip-01-stage-01.f32", "clip-01-stage-02.f32", "clip-02-stage-01.f32"):
            self.assertEqual((self.a / name).read_bytes(), (self.b / name).read_bytes())

    def test_metadata_only_edit_and_move(self):
        self.bake()
        other = self.root / "same.WAV"
        other.write_bytes(wave([0] * 7 + [1], note=b"something else"))
        report = self.cli("edit", "--base", self.a, "--dest", self.b, "--replace", 1, other, "--move", 1, 30)
        self.assertEqual(report["dsp_frames"], 0)
        self.assertEqual(report["frames"], 42)
        self.assertEqual(report["mix"]["processed"]["ranges"], [[2, 14], [25, 42]])
        self.assertEqual(signal(self.b)[37 * 4:], floats([0.5, 0, 0, 0, 0.25]))
        self.verify(self.b, report["revision"])
        c = self.root / "third"
        undo = self.cli("undo", "--base", self.b, "--dest", c)
        self.assertEqual(undo["mix"]["removed_frames"], 17)
        self.assertEqual(tree(self.a), tree(c))

    def test_stereo_fir_with_sparse_taps_and_changed_length(self):
        def stereo(name, samples):
            path = self.root / name
            path.write_bytes(wave(samples, channels=2, ext=True, rate=44100))
            return path

        a = stereo("a.wav", [1, -1, 0, -0.0, 0.5, 0.25])
        b = stereo("b.wav", [1, -1])
        self.cli("bake", "--clip", 0, a, "fir:1:0:0.5", "--dest", self.a)
        self.assertEqual(signal(self.a), floats([1, -1, 0, 0, 1, -0.25, 0, 0, 0.25, 0.125]))
        report = self.cli("edit", "--base", self.a, "--replace", 1, b, "--dest", self.b)
        self.assertEqual(signal(self.b), floats([1, -1, 0, 0, 0.5, -0.5]))
        self.assertEqual(report["mix"]["removed_frames"], 2)
        self.verify(self.b, report["revision"])
        c = self.root / "expanded"
        self.cli("undo", "--base", self.b, "--dest", c)
        self.assertEqual(tree(self.a), tree(c))

    def test_stereo_overlap_and_50ms_echo_tail(self):
        stereo_example(self.root)
        take = self.root / "stereo.wav"
        baked = self.cli("bake", "--clip", 0, take, "gain:0.5,echo:2400:0.25,fir:1:0.5",
                         "--clip", 10800, take, "gain:0.25", "--dest", self.a)
        self.assertEqual((baked["dsp_frames"], baked["frames"], baked["unique_sources"]), (52801, 22800, 1))
        info = self.cli("edit", "--base", self.a, "--replace", 1, self.root / "stereo-edit.wav", "--dest", self.b)
        self.assertEqual((info["dsp_frames"], info["reused_stage_frames"]), (7, 52794))
        self.assertEqual(info["mix"]["processed"]["ranges"], [[11999, 12001], [14399, 14401]])
        self.assertEqual(info["mix"]["reused_frames"], 22796)
        before, after = signal(self.a), signal(self.b)
        self.assertEqual([i // 4 for i in range(0, len(before), 4) if before[i:i + 4] != after[i:i + 4]],
                         [2 * n for n in (11999, 12000, 14399, 14400)])
        self.verify(self.b, info["revision"])

    def test_signed_zero_parameter_and_pcm(self):
        self.cli("bake", "--clip", 0, self.hit, "gain:0", "--dest", self.a)
        report = self.cli("edit", "--base", self.a, "--chain", 1, "gain:-0", "--dest", self.b)
        self.assertEqual(report["dsp_frames"], 8)
        self.assertEqual((self.b / "clip-01-stage-01.f32").read_bytes(), floats([-0.0] * 8))
        self.verify(self.b, report["revision"])

    def test_quiet_neighbour_survives_rounding_when_loud_clip_is_muted(self):
        tiny = self.root / "tiny.wav"
        tiny.write_bytes(wave([2 ** -30]))
        self.cli("bake", "--clip", 0, self.hit, "dry", "--clip", 7, tiny, "dry", "--dest", self.a)
        self.assertEqual(signal(self.a)[-4:], floats([1.0]))
        info = self.cli("edit", "--base", self.a, "--chain", 1, "gain:0", "--dest", self.b)
        self.assertEqual(info["mix"]["processed"]["ranges"], [[7, 8]])
        self.assertEqual(signal(self.b)[-4:], floats([2 ** -30]))
        self.verify(self.b, info["revision"])

    def test_new_stage_removed_stage_hit_and_clipped_change(self):
        # Even with a changed source, an identical clipped signal needs no downstream work.
        self.cli("bake", "--clip", 0, self.hit, "clip:0.25,echo:7:0.5", "--dest", self.a)
        info = self.cli("edit", "--base", self.a, "--replace", 1, self.edit, "--dest", self.b)
        self.assertEqual(info["dsp_frames"], 1)
        self.assertEqual(info["clips"][0]["stages"][1]["reason"], "hit")
        self.assertEqual(info["mix"]["processed"]["frames"], 0)
        self.verify(self.b, info["revision"])
        c, d = self.root / "added", self.root / "removed"
        info = self.cli("edit", "--base", self.b, "--chain", 1, "clip:0.25,echo:7:0.5,fir:1:0.25", "--dest", c)
        self.assertEqual((info["dsp_frames"], info["reused_stage_frames"]), (16, 23))
        self.verify(c, info["revision"])
        info = self.cli("edit", "--base", c, "--chain", 1, "clip:0.25", "--dest", d)
        self.assertEqual((info["dsp_frames"], info["clips"][0]["removed_stages"]), (0, 2))
        self.assertEqual(info["mix"]["removed_frames"], 8)
        self.verify(d, info["revision"])

    def test_many_small_edits_against_cold(self):
        self.bake()
        base = self.a
        rng = random.Random(5709)
        choices = ("dry", "gain:-0.75", "echo:3:0.2,clip:0.3", "fir:0:1:0:-0.5",
                   "echo:7:0.5,echo:3:-0.25,clip:0.25", "gain:0.125,fir:1:0.1,clip:0.3")
        for i in range(18):
            wav = self.root / f"take{i}.wav"
            wav.write_bytes(wave([rng.randrange(-5, 6) / 8 for _ in range(rng.randrange(1, 23))]))
            target = self.root / f"next{i}"
            info = self.cli("edit", "--base", base, "--dest", target, "--chain", rng.randint(1, 3),
                            rng.choice(choices), "--replace", rng.randint(1, 3), wav,
                            "--move", rng.randint(1, 3), rng.randint(0, 20))
            self.verify(target, info["revision"])
            base = target

    def test_unknown_effects_invalid_arguments_and_limits(self):
        for bad in ("reverb", "compressor:2", "lv2:gain", "gain:nan", "gain:inf", "echo:2.5:0.5",
                    "echo:4:2:1", "fir:1:0", "clip:0", ",".join(["gain:1"] * 7)):
            report = self.cli("bake", "--clip", 0, self.hit, bad, "--dest", self.a, code=1)
            self.assertEqual((report["phase"], report["active_clip"], report["requested_chain"]), ("recipe", 1, bad))
        self.cli("bake", "--clip", 999999, self.hit, "dry", "--dest", self.a, code=1)
        self.cli("bake", "--clip", 0, self.hit, "dry", code=2)
        self.cli("unknown", code=2)
        self.assertFalse(self.a.exists())
        self.bake()
        for args in (("--chain", 0, "dry"), ("--chain", 4, "dry"), ("--move", 1, -1),
                     ("--move", 1, 2, "--move", 1, 3), ("--expect", "0" * 64)):
            self.cli("edit", "--base", self.a, "--dest", self.b, *args, code=1)
        self.assertFalse(self.b.exists())

    def test_nonfloat_incomplete_and_nonfinite(self):
        good = wave([0.5])
        malformed = self.root / "bad.wav"
        for data in (b"", good[:-1], good + b"x", good[:20] + b"\x01" + good[21:], wave([]),
                     wave([float("nan")]), wave([float("inf")]), good.replace(b"JUNK", b"data"),
                     good.replace(b"JUNK", b"LINK"), good.replace(b"fact\x04\0\0\0\1", b"fact\x04\0\0\0\2"),
                     wave([1], ext=True).replace(d5.F32_GUID, bytes(16))):
            malformed.write_bytes(data)
            report = self.cli("bake", "--clip", 0, malformed, "dry", "--dest", self.a, code=1)
            self.assertEqual(report["phase"], "input")
        for data in (wave([1], rate=44100), wave([0, 1], channels=2)):
            malformed.write_bytes(data)
            self.cli("bake", *self.clips, "--clip", 0, malformed, "dry", "--dest", self.a, code=1)
        self.assertFalse(self.a.exists())

    def test_overflow_reports_phase_and_prior_work(self):
        loud = self.root / "loud.wav"
        loud.write_bytes(wave([3e38]))
        info = self.cli("bake", *self.clips, "--clip", 0, loud, "gain:3", "--dest", self.a, code=1)
        self.assertEqual((info["phase"], info["active_clip"], info["active_stage"], info["dsp_frames"]),
                         ("effect", 4, 1, 40))
        info = self.cli("bake", "--clip", 0, loud, "dry", "--clip", 0, loud, "dry", "--dest", self.a, code=1)
        self.assertEqual(info["phase"], "mix")
        self.assertFalse(self.a.exists())

    def test_reject_links_at_input_bundle_and_output(self):
        alias = self.root / "alias.wav"
        alias.symlink_to(self.hit)
        link = self.root / "link"
        link.symlink_to(self.root)
        for bad in (alias, link / self.hit.name, self.root / ".." / self.root.name / self.hit.name):
            self.cli("bake", "--clip", 0, bad, "dry", "--dest", self.a, code=1)
        self.cli("bake", *self.clips, "--dest", link / "first", code=1)
        hard = self.root / "hard.wav"
        os.link(self.hit, hard)
        self.cli("inspect", *self.clips, code=1)
        hard.unlink()
        self.bake()
        self.cli("edit", "--base", link / "first", "--dest", self.b, code=1)
        self.cli("edit", "--base", self.a, "--dest", self.a / "subdir", code=1)
        member = self.a / "clip-01-stage-01.f32"
        peer = self.root / "peer"
        member.rename(peer)
        member.symlink_to(peer)
        self.cli("edit", "--base", self.a, "--dest", self.b, code=1)
        member.unlink()
        os.link(peer, member)
        self.cli("restore", "--base", self.a, "--dest", self.b, code=1)
        self.assertFalse(self.b.exists())

    def test_tampering_missing_files_and_inventory(self):
        self.bake()
        first = tree(self.a)
        for name, data in first.items():
            path = self.a / name
            for bad in (data[:-1], data[:-1] + bytes([data[-1] ^ 1])):
                path.write_bytes(bad)
                self.cli("edit", "--base", self.a, "--dest", self.b, code=1)
            path.write_bytes(data)
        for value in ("../../elsewhere", None, [], 42):
            doc = json.loads(first["manifest.json"])
            doc["history"][0][0]["source"] = value
            (self.a / "manifest.json").write_bytes(d5.encode(doc))
            self.cli("restore", "--base", self.a, "--dest", self.b, code=1)
        (self.a / "manifest.json").write_bytes(first["manifest.json"])
        (self.a / "extra").write_bytes(b"extra")
        self.cli("verify", "--base", self.a, code=1)
        (self.a / "extra").unlink()
        (self.a / "mix.wav").unlink()
        self.cli("restore", "--base", self.a, "--dest", self.b, code=1)
        self.assertFalse(self.b.exists())

    def test_cold_verify_detects_even_rehashed_cache(self):
        base = self.bake()
        state, _ = d5.load_bundle(self.a, base["revision"], {})
        state.stages[0][1] = bytes(len(state.stages[0][1]))
        state.mix = bytes(len(state.mix))
        for name, data in state.files().items():
            (self.a / name).write_bytes(data)
        self.cli("verify", "--base", self.a, "--expect", base["revision"], code=1)
        report = self.cli("verify", "--base", self.a, code=1)
        self.assertEqual(report["phase"], "compare")
        self.assertIn("clip-01-stage-01.f32", report["mismatched_files"])
        self.assertGreater(report["mix_mismatch"]["frames"], 0)
        self.assertEqual(report["mismatched_samples"], 8)
        self.assertEqual(report["max_abs_error"], 0.625)
        self.assertGreater(report["rms_error"], 0)

    def test_no_overwrite_cancel_short_write_and_change_before_commit(self):
        self.bake()
        first = tree(self.a)
        self.cli("bake", *self.clips, "--dest", self.a, code=1)
        self.assertEqual(tree(self.a), first)
        with mock.patch.object(os, "write", return_value=2):
            report = self.cli("edit", "--base", self.a, "--dest", self.b, code=1)
            self.assertEqual(report["phase"], "write")
        with mock.patch.object(d5, "check_files", side_effect=KeyboardInterrupt):
            report = self.cli("bake", *self.clips, "--dest", self.b, code=130)
            self.assertEqual((report["phase"], report["status"]), ("readback", "cancelled"))
        real = d5.write_new

        def replace_input(path, data):
            real(path, data)
            self.edit.write_bytes(wave([0.125]))

        with mock.patch.object(d5, "write_new", side_effect=replace_input):
            report = self.cli("edit", "--base", self.a, "--dest", self.b, "--replace", 1, self.edit, code=1)
            self.assertEqual(report["phase"], "recheck")
        self.assertFalse(self.b.exists())
        self.assertEqual(tree(self.a), first)

    def test_interrupt_after_rename_reports_publication(self):
        import freeze_archive
        real_commit = freeze_archive.archive_commit

        def interrupt_after(*args):
            real_commit(*args)
            raise KeyboardInterrupt

        with mock.patch.object(freeze_archive, "archive_commit", side_effect=interrupt_after):
            info = self.bake()
        self.assertTrue(info["published"] and info["warnings"])
        self.assertIn("KeyboardInterrupt", info["warnings"][0])
        self.verify(self.a, info["revision"])
        blocked = self.cli("bake", *self.clips, "--dest", self.a, code=1)
        self.assertEqual(blocked["dsp_frames"], 0)

    def test_refuse_new_revision_at_capacity_without_losing_undo(self):
        with mock.patch.object(d5, "MAX_HISTORY", 2):
            self.bake()
            self.cli("edit", "--base", self.a, "--replace", 1, self.edit, "--dest", self.b)
            third = self.root / "third"
            refused = self.cli("edit", "--base", self.b, "--chain", 2, "dry", "--dest", third, code=1)
            self.assertIn("revision history", refused["reason"])
            self.cli("undo", "--base", self.b, "--dest", third)
            self.assertEqual(tree(self.a), tree(third))

    def test_standalone_in_clean_profile(self):
        app = self.root / "d5-wav"
        self.cli("standalone", "--dest", app)
        self.cli("standalone", "--dest", app, code=1)
        clean = self.root / "empty profile"
        clean.mkdir()
        standalone = clean / "renamed"
        app.rename(standalone)

        def invoke(*args, code=0):
            result = subprocess.run([standalone, *map(str, args)], cwd=clean, capture_output=True,
                                    env={"HOME": str(clean), "PATH": "", "LANG": "C"})
            self.assertEqual(result.returncode, code, result)
            self.assertFalse(result.stderr)
            return json.loads(result.stdout)

        baked = invoke("bake", *self.clips, "--dest", self.a)
        info = invoke("edit", "--base", self.a, "--expect", baked["revision"], "--dest", self.b,
                      "--replace", 1, self.edit)
        self.assertEqual(info["dsp_frames"], 5)
        self.assertTrue(invoke("verify", "--base", self.b)["bit_exact"])
        self.assertEqual(invoke("edit", "--base", self.b, "--dest", self.a, code=1)["phase"], "destination")
        self.assertEqual(list(clean.iterdir()), [standalone])


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--example":
        folder = Path(sys.argv[2]).absolute()
        folder.mkdir(mode=0o700)
        example(folder)
        stereo_example(folder)
    else:
        unittest.main()
