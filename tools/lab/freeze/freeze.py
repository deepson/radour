#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Inspect or render a fresh, synthetic Ardour session. No input session is accepted."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
from builder import compile_worker
from safety import (END, FILES, clone, directory, preflight, publish, read_file, require,
                    seal, snapshot, wave_pcm, write_new)


ROOT = Path(__file__).resolve().parents[3]
PREFIXES = ("expander", "expander,reverb", "expander,reverb,eq")
BUNDLES = ("a-exp", "a-reverb", "a-eq", "reasonablesynth")


def stage_plugins(build, private):
    """Only bundled files from the explicitly trusted build. The worker blocks external plugin access."""
    # Make the allowed module tree self-contained, including the sole backend.
    for rel in ("backends/dummy/libdummy_audiobackend.so", "panners/1in2out/libpan1in2out.so",
                "panners/2in2out/libpan2in2out.so", "panners/stereobalance/libpanbalance.so"):
        target = private / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        write_new(target, read_file(build / "libs" / rel))
    for name in BUNDLES:
        bundle = Path("LV2") / (name + ".lv2")
        base = private / bundle
        base.mkdir(parents=True)
        allowed = {"manifest.ttl", name + ".so", name + ".ttl"}
        if name == "a-exp":
            allowed.add("a-exp#stereo.ttl")
        for filename in sorted(allowed):
            data = read_file(build / "libs" / bundle / filename)
            if filename == "manifest.ttl":
                links = re.findall(r"lv2:binary\s+<([^>]+)>", data.decode())
                require(set(links) == {name + ".so"}, "Unexpected bundled library")
            write_new(base / filename, data)


def read_report(stdout):
    report = {}
    for line in stdout.splitlines():
        if line.startswith("D5 "):
            _, name, value = line.split(" ", 2)
            require(name not in report, "Duplicate worker report")
            report[name] = value
    return report


class Job:
    """One private worker, one sealed dry fixture, a fresh profile for every child."""

    def __init__(self, build, tmp, sanitize=False, *, gain_fixture=False):
        self.build = build.absolute()
        self.tmp = tmp
        self.binary = tmp / "worker"
        self.original = tmp / "seed" / "Fixture"
        self.private = tmp / "bundled"
        self.empty = self.private / "empty"
        self.empty.mkdir(parents=True)
        with directory(self.build):
            require(":" not in str(self.build), "Unsafe search path")
        stage_plugins(self.build, self.private)
        self.env = dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=tmp, TMPDIR=tmp)
        self.core = compile_worker(ROOT, self.build, self.binary, self.env, sanitize)
        self.env.update(LD_LIBRARY_PATH=tmp / "runtime", ARDOUR_NO_PATCHFILES="1",
                        ARDOUR_CONFIG_PATH=self.empty,
                        ARDOUR_DATA_PATH=self.empty,
                        ARDOUR_DLL_PATH=self.private, ARDOUR_BACKEND_PATH=self.private / "backends/dummy",
                        ARDOUR_PANNER_PATH=self.empty, ARDOUR_SURFACES_PATH=self.empty,
                        LADSPA_PATH=self.empty, LV2_PATH=self.empty, VST_PATH=self.empty, VST3_PATH=self.empty)
        if sanitize:
            self.env.update(ASAN_OPTIONS="detect_leaks=0", UBSAN_OPTIONS="halt_on_error=1")
        write_new(self.tmp / "outside", b"unreadable after isolation")
        self.original.parent.mkdir()
        report, data = self.worker(self.original.parent, "seed-gain" if gain_fixture else "seed", 1, 0, -1)
        require(not data and int(report["end"]) == END, "Incomplete dry fixture")
        self.files = snapshot(self.original)
        preflight(self.files)
        self.digest = seal(self.files)

    def worker(self, folder, mode, count, tail, cancel, edit=()):
        write_new(folder / ".private-worker", b"D5\n")
        profile = dict(self.env, HOME=folder, TMPDIR=folder, XDG_CONFIG_HOME=folder,
                       XDG_CACHE_HOME=folder, XDG_DATA_HOME=folder)
        with tempfile.TemporaryFile(dir=folder) as audio:
            fd = audio.fileno()
            result = subprocess.run([self.binary, mode, str(count), str(tail), str(cancel), str(fd), *map(str, edit)],
                                    env=profile, cwd=folder, pass_fds=(fd,), capture_output=True,
                                    text=True, timeout=60)
            require(result.returncode == 0, f"Worker failed ({result.returncode}): {result.stderr[-1500:]}")
            scans = list(folder.glob("*/plugin_metadata/scan_log"))
            require(len(scans) == 1, "Missing private plugin audit")
            entries = ET.fromstring(read_file(scans[0]))
            approved = {"urn:ardour:a-exp", "urn:ardour:a-exp#stereo", "urn:ardour:a-eq",
                        "urn:ardour:a-reverb", "https://community.ardour.org/node/7596"}
            require(len(entries) == len(approved) and {e.get("path") for e in entries} == approved and
                    all(e.get("type") == "LV2" and str(self.private / "LV2") in e.get("scan-log", "")
                        for e in entries), "Unexpected plugin discovered")
            audio.seek(0)
            data = audio.read(2 << 20)
            require(not audio.read(1), "Oversized WAV")
            return read_report(result.stdout), data

    def unchanged(self):
        require(seal(snapshot(self.original)) == self.digest == seal(self.files), "Original session changed")

    def copy_run(self, mode, count, tail, cancel=-1, edit=()):
        self.unchanged()
        with tempfile.TemporaryDirectory(dir=self.tmp) as work:
            folder = Path(work)
            target = folder / "Fixture"
            clone(self.files, target)
            try:
                report, data = self.worker(folder, mode, count, tail, cancel, edit)
                require(report.get("regions") == "500", "Incomplete playlist")
                require(all(read_file(target / name) == self.files[name] for name in FILES),
                        "Worker wrote back the session or sources")
                return report, data
            finally:
                self.unchanged()

    def inspect(self):
        report, data = self.copy_run("inspect", 3, 0)
        require(not data and report["routing"] == "stereo-identity" and report["sidechain"] == "off" and
                report["latency"] == "0", "Unexpected insert configuration")
        return dict(routing=report["routing"], sidechain=report["sidechain"], latency=0,
                    status="ready", core=self.core, fixture="synthetic", track="Speaker", regions=500, rate=48000,
                    channels=2, end=END, tail_range=[0, 48000], prefixes=PREFIXES, signals=["prefix", "chain"],
                    original_sha256=self.digest, dry_session_unchanged=True, wav=None)

    def render(self, prefix, tail, signal="prefix", cancel=-1, *, save=True):
        require(prefix in PREFIXES and 0 <= tail <= 48000 and signal in ("prefix", "chain"), "Invalid selection")
        count = PREFIXES.index(prefix) + 1
        frames = END + tail
        report, data = self.copy_run(signal, count, tail, cancel)
        stats = dict(core=self.core, prefix=prefix, signal=signal, freeze_calls=int(report["freeze_calls"]),
                     original_sha256=self.digest, dry_session_unchanged=True, wav=None)
        if cancel >= 0:
            require(report["status"] == "cancelled" and not data and stats["freeze_calls"] >= cancel,
                    "Unconfirmed cancellation")
            return dict(stats, status="cancelled")
        require(report["status"] == "verified" and report["hit_calls"] == "0" and
                report["invalidation"] == "Stale->Empty", "Missing cache verification")
        native, other = self.copy_run("native", 3 if signal == "chain" else count, tail)
        pcm = wave_pcm(data, frames, 2)
        reference = wave_pcm(other, frames, 2)
        digest = hashlib.sha256(pcm).hexdigest()
        require(pcm == reference and digest == report["pcm"] == native["pcm"], "Native bounce differs")
        self.unchanged()
        stats.update(status="verified", frames=frames, rate=48000, channels=2, tail=tail,
                     hit_calls=0, suffix_blocks=int(report["suffix_blocks"]), invalidation=report["invalidation"],
                     native_bit_exact=True, pcm_sha256=digest, key=report["key"], stale_key=report["stale_key"])
        if save:
            stats["wav"] = str(publish(data, frames, reference))
        return stats

    def incremental(self, prefix, tail, checkpoint, regions, discard=False, save=False):
        """One synthetic gain edit and a repeated request with the same in-process cache."""
        check_edit(prefix, tail, checkpoint, regions)
        count = PREFIXES.index(prefix) + 1
        frames = END + tail
        edit = (checkpoint, *regions)
        report, wav = self.copy_run("discard" if discard else "incremental", count, tail, edit=edit)
        native, other = self.copy_run("native-edit", count, tail, edit=edit)
        pcm = wave_pcm(wav, frames, 2)
        reference = wave_pcm(other, frames, 2)
        errors = accuracy(pcm, reference)
        digest = hashlib.sha256(pcm).hexdigest()
        require(errors["mismatched_samples"] == 0 and
                digest == report["first_pcm"] == report["pcm"] == native["pcm"], "Edited PCM differs from full bounce")
        counts = {name: int(report[name]) for name in (
            "total_blocks", "cold_calls", "initial_hit_calls", "preparation_blocks", "first_edit_frame",
            "reused_frames", "reused_blocks", "recomputed_blocks", "repeat_hits", "repeat_blocks",
            "dry_changed_frames", "later_region_changes", "nonzero_gap_frames", "gap_changes",
            "tail_changes", "clip_only_wrong_frames")}
        decision = report["decision"]
        resumed = decision == "resume"
        require(decision in ("resume", "full-changed-history", "full-lost-state") and
                (decision == "full-lost-state") == discard and
                counts["total_blocks"] == (frames + 255) // 256 and counts["preparation_blocks"] == checkpoint and
                counts["reused_blocks"] == (checkpoint if resumed else 0) and
                counts["reused_frames"] == counts["reused_blocks"] * 256 <= counts["first_edit_frame"] and
                counts["recomputed_blocks"] + counts["reused_blocks"] == counts["total_blocks"] and
                counts["initial_hit_calls"] == counts["repeat_blocks"] == 0 and counts["repeat_hits"] == 1 and
                report["old_key"] != report["new_key"], "Unverified checkpoint or cache accounting")
        if not resumed:
            counts["fallback_calls"] = int(report["fallback_calls"])
            require(counts["fallback_calls"] * 2 == counts["cold_calls"], "Incomplete fallback")
        self.unchanged()
        result = dict(status="verified", experiment=True, core=self.core, prefix=prefix, frames=frames,
                      tail=tail, rate=48000, channels=2, edited_regions=list(regions), gain_factor=0.5,
                      original_sha256=self.digest, dry_session_unchanged=True, native_bit_exact=True,
                      decision=decision, pcm_sha256=digest, old_key=report["old_key"], new_key=report["new_key"],
                      wav=None, **counts, **errors)
        if save:
            result["wav"] = str(publish(wav, frames, reference))
        return result


def check_edit(prefix, tail, checkpoint, regions):
    require(prefix in PREFIXES[1:] and 0 <= tail <= 48000, "Select a prefix containing Reverb and a tail in 0..48000")
    require(0 < checkpoint * 256 < END, f"checkpoint-blocks must be in 1..{(END - 1) // 256}")
    require(regions and sorted(set(regions)) == list(regions) and 1 <= regions[0] <= regions[-1] <= 500,
            "Select unique region numbers in increasing order from 1 to 500")


def accuracy(pcm, reference):
    """Count differing Float32 bit patterns, including signed zeros, separately from numeric error."""
    require(len(pcm) == len(reference) > 0 and len(pcm) % 8 == 0, "Incompatible stereo PCM")
    samples = len(pcm) // 4
    different = sum(a != b for a, b in zip(struct.iter_unpack("<I", pcm), struct.iter_unpack("<I", reference)))
    peak = squared = 0.0
    for (a,), (b,) in zip(struct.iter_unpack("<f", pcm), struct.iter_unpack("<f", reference)):
        delta = abs(a - b)
        require(math.isfinite(delta), "Non-finite PCM error")
        peak = max(peak, delta)
        squared += delta * delta
    return dict(compared_samples=samples, mismatched_samples=different,
                max_abs_error=peak, rms_error=math.sqrt(squared / samples))


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--build", required=True, type=Path, help="Trusted local Linux Waf build (read only)")
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("inspect", help="Validate the fixture, ACE routing and available offline boundaries")
    render = sub.add_parser("render", allow_abbrev=False, help="Render and verify one new temporary stereo WAV")
    render.add_argument("--prefix", choices=PREFIXES, required=True, help="Ordered ACE inserts, from the first")
    render.add_argument("--tail", type=int, required=True, help="Explicit tail cutoff in samples (0..48000)")
    render.add_argument("--signal", choices=("prefix", "chain"), default="prefix",
                        help="After the selected prefix (default) or after the remaining ACE inserts")
    render.add_argument("--cancel-after", type=int, help="Request cancellation after N prefix DSP calls")
    incremental = sub.add_parser("incremental", allow_abbrev=False,
                                 help="Experiment with one retained state and synthetic gain edits")
    incremental.add_argument("--prefix", choices=PREFIXES[1:], required=True)
    incremental.add_argument("--tail", type=int, required=True, help="Tail cutoff in samples (0..48000)")
    incremental.add_argument("--checkpoint-blocks", type=int, required=True, help="Park after N blocks of 256 frames")
    incremental.add_argument("--region", type=int, required=True, action="append",
                             help="Halve the gain of region 1..500. Repeat in increasing order for a batch")
    incremental.add_argument("--discard-state", action="store_true", help="Exercise refusal and full recomputation")
    incremental.add_argument("--save-wav", action="store_true", help="Publish the verified repeat as a temporary WAV")
    if not argv:
        parser.print_help()
        return None
    opts = parser.parse_args(argv)
    if opts.action == "incremental":
        try:
            check_edit(opts.prefix, opts.tail, opts.checkpoint_blocks, opts.region)
        except ValueError as error:
            parser.error(str(error))
    if opts.action == "render":
        if not 0 <= opts.tail <= 48000:
            parser.error("tail must be in 0..48000")
        blocks = (END + opts.tail + 255) // 256
        calls = 2 * blocks * (1, 2, 4)[PREFIXES.index(opts.prefix)]
        if opts.cancel_after is not None and not 0 <= opts.cancel_after <= calls:
            parser.error(f"cancel-after must be in 0..{calls}")
    return opts


def main(argv):
    opts = arguments(argv)
    if opts is None:
        return 0
    try:
        with tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp") as work:
            job = Job(opts.build, Path(work))
            if opts.action == "inspect":
                result = job.inspect()
            elif opts.action == "incremental":
                result = job.incremental(opts.prefix, opts.tail, opts.checkpoint_blocks, opts.region,
                                         opts.discard_state, opts.save_wav)
            else:
                result = job.render(opts.prefix, opts.tail, opts.signal,
                                    -1 if opts.cancel_after is None else opts.cancel_after)
        print(json.dumps(result, sort_keys=True))
        return 130 if result["status"] == "cancelled" else 0
    except KeyboardInterrupt:
        print("Interrupted", file=sys.stderr)
        return 130
    except (OSError, ValueError, KeyError, TypeError, ET.ParseError, subprocess.SubprocessError) as error:
        print(f"Refused: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
