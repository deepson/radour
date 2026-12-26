#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""D5 acceptance probe. One pinned ACE Compressor on synthetic voice edits only."""
import contextlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
import voice_cache as voice
from test_voice_cache import CUTS, example
from wav_cache import (Parser, Usage, check_files, difference, directory, encode, finite, make_wav,
                       publish_output, read_file, require, sha, write_new)


PIN = {
    "a-comp.so": "cb452e5d3bbbe22de1088dc2467fab1fa1c97335fedc415298709c28c0e895a6",
    "manifest.ttl": "142284e9513ddedea93b2bd599f8465be39170c10bce72ba42db39c5789a1f97",
    "a-comp.ttl": "101de4bcde8542ac8ffa61521740c7f710fbe4ae05a8b92631c5652fbeb8d567",
}
BUNDLE = "lib/ardour9/LV2/a-comp.lv2"
URI = "urn:ardour:a-comp"
BLOCK = 128
RATE = 48000
FORMAT = (RATE, 1)
NATIVE = Path(__file__).absolute().with_name("ace_lv2.cc")


def pinned(root):
    data = {}
    for name, digest in PIN.items():
        data[name] = read_file(root.absolute() / BUNDLE / name, 65536)
        require(sha(data[name]) == digest, f"Unexpected Linux-61 ACE file: {name}")
    return data


def environment(root):
    return dict(HOME=str(root / "home"), TMPDIR=str(root / "home"), LANG="C", PATH="",
                XDG_CONFIG_HOME=str(root / "home/config"), XDG_CACHE_HOME=str(root / "home/cache"),
                XDG_DATA_HOME=str(root / "home/data"), LV2_PATH=str(root / "a-comp.lv2"))


def settings(threshold):
    require(type(threshold) in (float, int) and -60 <= threshold <= 0, "Threshold outside -60..0 dB")
    return struct.pack("<6f", 3, 280, 1, 4, threshold, 0)


class Host:
    """One new process and new LV2 instance per cold pass, with no inherited plugin or display environment."""
    def __init__(self, work, bundle):
        self.work = work
        self.bundle = bundle
        self.calls = self.instances = 0
        home = work / "home"
        home.mkdir(mode=0o700)
        env = environment(work)
        env["PATH"] = "/usr/bin"
        cmd = ["/usr/bin/c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-O1", str(NATIVE),
               "-o", "ace-worker", "-Wl,--no-as-needed", "-lcairo", "-lm", "-ldl", "-lcrypto", "-lseccomp"]
        built = subprocess.run(cmd, env=env, cwd=work, input=b"", capture_output=True)
        require(not built.returncode, "ACE worker build failed: " + built.stderr.decode(errors="replace")[-1200:])
        self.executable = read_file(work / "ace-worker", 1 << 20)
        self.identity = dict(uri=URI, files=PIN, worker=sha(self.executable), rate=RATE, channels=1, block=BLOCK,
                             sidechain=False, enable=True, initial="fresh-instance", lv2_state=False)

    def run(self, pcm, controls, *, whole=False):
        require(sys.byteorder == "little" and 0 < len(pcm) <= 4000000 and len(pcm) % 4 == 0, "Invalid mono PCM")
        finite(pcm)
        frames = len(pcm) // 4
        with tempfile.TemporaryDirectory(dir=self.work) as temp:
            path = Path(temp)
            (path / "home").mkdir(mode=0o700)
            stage = path / "a-comp.lv2"
            stage.mkdir(mode=0o700)
            for name, data in self.bundle.items():
                write_new(stage / name, data)
            check_files(stage, self.bundle)
            worker = path / "ace-worker"
            write_new(worker, self.executable)
            require(read_file(worker) == self.executable, "Short worker copy")
            worker.chmod(0o700)
            result = subprocess.run([worker], cwd=path, env=environment(path), capture_output=True,
                                    input=struct.pack("<II", frames, whole) + controls + pcm)
            require(result.returncode == 0 and not result.stderr,
                    f"ACE worker failed ({result.returncode}): " + result.stderr.decode(errors="replace")[:500])
            require(not list((path / "home").iterdir()), "Profile changed")
            check_files(stage, self.bundle)
        require(len(result.stdout) == len(pcm) + 4, "Incomplete ACE output")
        calls = struct.unpack_from("<I", result.stdout)[0]
        require(calls == (1 if whole else (frames + BLOCK - 1) // BLOCK), "Incorrect LV2 run count")
        output = result.stdout[4:]
        finite(output)
        self.instances += 1
        self.calls += calls
        return output


@contextlib.contextmanager
def isolated_host(package):
    bundle = pinned(package)
    with tempfile.TemporaryDirectory(prefix="d5-ace61-", dir="/tmp") as temp:
        host = Host(Path(temp), bundle)
        yield host
        require(pinned(package) == bundle, "Package changed during probe")


def compare(actual, reference):
    require(len(actual) == len(reference) and len(actual) % 4 == 0, "PCM length mismatch")
    delta = difference(actual, reference, 4)
    peak = energy = 0.0
    if any(delta):
        for x, y in zip(memoryview(actual).cast("f"), memoryview(reference).cast("f")):
            peak = max(peak, abs(x - y))
            energy += (x - y) ** 2
    count = len(actual) // 4
    return dict(compared_samples=count, mismatched_samples=delta.count(1), first_mismatch=delta.find(b"\1"),
                max_abs_error=peak, rms_error=math.sqrt(energy / count), pcm_sha256=sha(actual),
                reference_sha256=sha(reference))


class ExactCache:
    """Private, run-local completed streams only. No claims about resuming from a PCM boundary."""
    def __init__(self, host):
        self.host = host
        self.entries = {}

    def render(self, pcm, threshold, report):
        controls = settings(threshold)
        identity = encode(self.host.identity) + controls
        key = sha(identity + pcm)
        blocks = (len(pcm) + 4 * BLOCK - 1) // (4 * BLOCK)
        report.update(key=key, threshold_db=threshold, input_sha256=sha(pcm), blocks=blocks,
                      render_calls=0, proof_calls=0, continuous_calls=0, reused_blocks=0)
        if key in self.entries:
            stored_id, stored_pcm, wet, proof = self.entries[key]
            require(stored_id == identity and stored_pcm == pcm and sha(wet) == proof["reference_sha256"],
                    "Unverified cache match")
            report.update(cache="hit", reused_blocks=blocks, proof=dict(proof), proof_source="stored")
            return wet
        report.update(cache="miss", proof_source="fresh", restart_block=0)
        start = self.host.calls
        wet = self.host.run(pcm, controls)
        report["render_calls"] = self.host.calls - start
        start = self.host.calls
        reference = self.host.run(pcm, controls)
        report.update(proof_calls=self.host.calls - start, proof=compare(wet, reference))
        require(wet == reference, "Independent ACE instance mismatch")
        start = self.host.calls
        continuous = self.host.run(pcm, controls, whole=True)
        report.update(continuous_calls=self.host.calls - start, continuous=compare(wet, continuous))
        require(wet == continuous, "ACE continuous pass mismatch")
        self.entries[key] = (identity, pcm, wet, dict(report["proof"]))
        return wet


def arrangement(path, edit, previous, report):
    # Reuse D5's trimmed regions and fades, with one known, stateful tone filter before ACE.
    regions, sources = [], {}
    for number, (start, name, offset, length, fade_in, fade_out) in enumerate(CUTS, 1):
        if number == 2:
            if edit == "shift":
                start += 137
            if edit == "replace":
                name = "new"
        data = read_file(path / (name + ".wav"))
        digest = sha(data)
        sources[digest] = data
        regions.append(dict(source=digest, start=start, offset=offset, length=length,
                            fade_in=fade_in, fade_out=fade_out))
    recipe = dict(regions=regions, block=BLOCK, bus="smooth:0.64", tail=16101)
    project = voice.Voice([recipe], sources)
    require(project.fmt == FORMAT, "Expected synthetic 48 kHz mono")
    stats = {}
    voice.render(project, previous, stats)
    proof_calls = 0
    if previous is None or previous.history != project.history:
        cold = voice.Voice([recipe], sources)
        voice.render(cold, None, {})
        require(cold.cache == project.cache, "Incremental signal differs before ACE")
        proof_calls = cold.blocks
    else:
        require(project.cache == previous.cache, "Unchanged arrangement differs")
    report.update(region_blocks=stats["region_blocks"], mix_blocks=stats["mix_blocks"],
                  filter_blocks=stats["dsp_blocks"], reused_filter_blocks=stats["reused_dsp_blocks"],
                  filter_proof_blocks=proof_calls, dry_sha256=sha(project.cache["dry.f32"]))
    return project


def unsafe_splices(host, before, after, baseline, wet, threshold):
    """Negative controls only. Never store either intentionally incorrect candidate."""
    require(len(before) == len(after), "Expected equal take lengths")
    width = 4 * BLOCK
    # The last LV2 call can be short. Include it in both the comparison and the count.
    delta = bytearray(before[i:i + width] != after[i:i + width] for i in range(0, len(before), width))
    first, stop = delta.index(1), delta.rindex(1) + 1
    require(0 < first < stop < len(delta), "Expected changed middle take")
    start = first * BLOCK * 4
    end = stop * BLOCK * 4
    require(before[end:] == after[end:] and baseline[:start] == wet[:start], "Unexpected edit boundary")
    calls = host.calls
    reset = baseline[:start] + host.run(after[start:], settings(threshold))
    splice = wet[:end] + baseline[end:]
    reset_error, suffix_error = compare(reset, wet), compare(splice, wet)
    require(reset_error["mismatched_samples"] and suffix_error["mismatched_samples"],
            "Fixture did not expose hidden ACE history")
    return dict(unchanged_prefix_blocks=first, changed_input_range=[first, stop],
                identical_suffix_input_blocks=len(delta) - stop, reset_at_edit=reset_error,
                reuse_old_suffix=suffix_error, negative_control_calls=host.calls - calls)


def experiment(host, report):
    root = Path(tempfile.mkdtemp(prefix="synthetic-", dir=host.work))
    example(root)
    cache = ExactCache(host)
    output = {}
    cases = []
    report.update(plugin=host.identity, profile="private-per-process", isolation="Landlock + seccomp",
                  controls=dict(attack_ms=3, release_ms=280, knee=1, ratio=4, makeup_db=0), cases=cases)
    base, baseline = None, None
    known = {}
    initial_calls, initial_instances = host.calls, host.instances
    for name, edit, threshold, expected in (
            ("initial", "original", -24, "miss"), ("repeat", "original", -24, "hit"),
            ("parameter", "original", -15, "miss"), ("parameter-repeat", "original", -15, "hit"),
            ("shift", "shift", -24, "miss"), ("shift-repeat", "shift", -24, "hit"),
            ("replace", "replace", -24, "miss"), ("restore", "original", -24, "hit")):
        report.update(phase="arrangement", active_case=name)
        row = dict(name=name)
        cases.append(row)
        project = arrangement(root, edit, known.get(edit, base), row)
        known[edit] = project
        pcm = project.cache[project.last]
        report.update(phase="ace")
        calls = host.calls
        wet = cache.render(pcm, threshold, row)
        total = row["render_calls"] + row["proof_calls"] + row["continuous_calls"]
        require(row["cache"] == expected and total == host.calls - calls,
                "Unexpected ACE cache decision")
        if expected == "miss":
            output[name + "-input.wav"] = make_wav(FORMAT, pcm)
            output[name + "-ace.wav"] = make_wav(FORMAT, wet)
        if name == "initial":
            base, baseline = project, wet
            require(wet != pcm, "Bypassed ACE")
        if name in ("shift", "replace"):
            report["phase"] = "negative-control"
            row["unsafe"] = unsafe_splices(host, base.cache[base.last], pcm, baseline, wet, threshold)
        if name == "parameter":
            require(wet != baseline and pcm == base.cache[base.last], "Missing parameter effect")
        if name == "restore":
            require(wet == baseline, "Undo differs from first render")
    report.pop("active_case")
    hits = sum(row["cache"] == "hit" for row in cases)
    report.update(hits=hits, misses=len(cases) - hits, instances=host.instances - initial_instances,
                  all_lv2_calls=host.calls - initial_calls,
                  render_calls=sum(row["render_calls"] for row in cases),
                  proof_calls=sum(row["proof_calls"] for row in cases),
                  continuous_calls=sum(row["continuous_calls"] for row in cases),
                  negative_control_calls=sum(row.get("unsafe", {}).get("negative_control_calls", 0) for row in cases))
    require(report["render_calls"] + report["proof_calls"] + report["continuous_calls"] +
            report["negative_control_calls"] == report["all_lv2_calls"],
            "Unaccounted plugin calls")
    return output


def main(argv=None):
    report = dict(phase="arguments", published=False)
    try:
        cli = Parser(description=__doc__, allow_abbrev=False)
        cli.add_argument("--package", type=Path, required=True, help="trusted DAW-Lab-Linux-61 root")
        cli.add_argument("--dest", type=Path, help="new directory for verified WAVs and report")
        args = cli.parse_args(argv)
        if args.dest:
            args.dest = args.dest.absolute()
            report.update(phase="destination", destination=str(args.dest))
            require(not args.dest.is_relative_to(args.package.absolute()), "Destination inside package")
            with directory(args.dest.parent) as fd:
                try:
                    os.stat(args.dest.name, dir_fd=fd, follow_symlinks=False)
                except FileNotFoundError:
                    pass
                else:
                    raise FileExistsError("Destination exists")
        report["phase"] = "package-and-build"
        with isolated_host(args.package) as host:
            output = experiment(host, report)
        if args.dest:
            def prepare(target, fd):
                report["phase"] = "write"
                proof = {k: v for k, v in report.items() if k != "destination"}
                output["report.json"] = encode(dict(proof, status="verified", phase="complete", published=True))
                for name, data in output.items():
                    write_new(target / name, data)
                check_files(target, output)
                report["phase"] = "publish"
                return dict(published=True)

            report.update(publish_output(args.dest, prepare, report, folder=True))
        report.update(status="verified", phase="complete")
        code = 0
    except (ValueError, OSError, subprocess.SubprocessError, KeyboardInterrupt) as error:
        code = 130 if isinstance(error, KeyboardInterrupt) else 2 if isinstance(error, Usage) else 1
        report.update(status="cancelled" if code == 130 else "refused", error_type=type(error).__name__,
                      reason=str(error) or "Interrupted")
    print(json.dumps(report, sort_keys=True, allow_nan=False))
    return code


if __name__ == "__main__":
    sys.exit(main())
