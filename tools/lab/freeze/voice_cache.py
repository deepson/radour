#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""D5 voice. Reversible WAV regions, linear fades and one continuous stateful bus."""
import argparse
import contextlib
import ctypes
import hashlib
import json
import math
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import struct
import sys

sys.dont_write_bytecode = True
from wav_cache import (MAX_CLIPS, MAX_FILE, MAX_FRAMES, MAX_HISTORY, MAX_RAW, MAX_STAGES, MAX_WORK,
                       Parser, Usage, check_files, difference, directory, encode, finite, make_wav, parse_wav,
                       publish_output, read_file, read_source, recheck, require, retained, sha, source_name,
                       summary, write_new)


# BEGIN voice runtime
FORMAT = "d5-voice-bus-v1"
SILENCE = 2.0 ** -120
FIELDS = ("start", "offset", "length", "fade_in", "fade_out")
BLOCKS = (32, 64, 128, 256, 512, 1024)


def chain(spec):
    require(type(spec) is str and 0 < len(spec) <= 512, "Invalid bus")
    result = []
    for item in spec.split(","):
        kind, *args = item.split(":")
        require(kind in ("compress", "smooth", "comb"), "Unknown bus effect")
        require(len(args) == (1 if kind == "smooth" else 2) and
                all(re.fullmatch(r"-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)", x) for x in args), "Invalid bus parameters")
        values = tuple(map(float, args))
        if kind == "comb":
            require(args[0].isdigit() and 1 <= values[0] <= 96000 and 0 < abs(values[1]) < 1,
                    "Expected comb:delay_frames:feedback, delay 1..96000 and 0 < |feedback| < 1")
            values = (int(values[0]), values[1])
        else:
            require(0 < values[-1] < 1 and (kind != "compress" or 0 < values[0] <= 1),
                    "Expected smooth:memory or compress:threshold:release")
        result.append((kind, *values))
    require(len(result) <= MAX_STAGES, "Too many bus effects")
    return result


def source_ids(history):
    require(type(history) is list and 1 <= len(history) <= MAX_HISTORY, "Invalid or full history")
    ids = set()
    for recipe in history:
        require(type(recipe) is dict and set(recipe) == {"regions", "bus", "tail", "block"} and
                type(recipe["tail"]) is int and 0 <= recipe["tail"] <= MAX_FRAMES and
                type(recipe["block"]) is int and recipe["block"] in BLOCKS and
                recipe["block"] == history[0]["block"], "Invalid block size or tail")
        chain(recipe["bus"])
        regions = recipe["regions"]
        require(type(regions) is list and 1 <= len(regions) <= MAX_CLIPS and
                len(regions) == len(history[0]["regions"]), "Invalid region count")
        for r in regions:
            require(type(r) is dict and set(r) == {"source", *FIELDS} and type(r["source"]) is str and
                    re.fullmatch("[0-9a-f]{64}", r["source"]) and
                    all(type(r[k]) is int and 0 <= r[k] <= MAX_FRAMES for k in FIELDS), "Invalid region")
            require(r["length"] and r["fade_in"] != 1 and r["fade_out"] != 1 and
                    r["fade_in"] + r["fade_out"] <= r["length"], "Invalid region length or fade bounds")
            ids.add(r["source"])
    return ids


def region_key(i):
    return f"region-{i + 1:02}.f32"


def bus_key(i):
    return f"bus-{i + 1:02}.f32"


def env_key(i):
    return f"env-{i + 1:02}.f32"


class Voice:
    def __init__(self, history, sources):
        self.history = history
        self.raw, self.audio, self.cache = {}, {}, {}
        self.fmt = None
        total = 0
        for digest in sorted(source_ids(history)):
            data = sources[digest]
            total += len(data)
            require(total <= MAX_RAW and sha(data) == digest, "Bad source hash or size limit exceeded")
            fmt, pcm = parse_wav(data)
            require(self.fmt in (None, fmt), "All WAVs must have the same rate and channels")
            self.fmt = fmt
            self.raw[digest], self.audio[digest] = data, pcm
        self.stride = 4 * self.fmt[1]
        for recipe in history:
            regions = recipe["regions"]
            for i, r in enumerate(regions):
                require((r["offset"] + r["length"]) * self.stride <= len(self.audio[r["source"]]),
                        f"Region {i + 1} exceeds source")
            self.end = max(r["start"] + r["length"] for r in regions)
            self.frames = self.end + recipe["tail"]
            self.effects = chain(recipe["bus"])
            work = sum(r["length"] for r in regions) + (len(self.effects) + 1) * self.frames
            require(self.frames <= MAX_FRAMES and work <= MAX_WORK, "Timeline or work limit exceeded")
        self.regions = history[-1]["regions"]
        self.block = history[-1]["block"]
        self.blocks = (self.frames + self.block - 1) // self.block
        self.last = bus_key(len(self.effects) - 1)

    def cut(self, i):
        r = self.regions[i]
        start = r["offset"] * self.stride
        return self.audio[r["source"]][start:start + r["length"] * self.stride]

    def sizes(self):
        sizes = {region_key(i): r["length"] * self.stride for i, r in enumerate(self.regions)}
        sizes["dry.f32"] = self.frames * self.stride
        for i, effect in enumerate(self.effects):
            sizes[bus_key(i)] = self.frames * self.stride
            if effect[0] == "compress":
                sizes[env_key(i)] = self.blocks * self.stride
        return sizes

    def files(self):
        require(self.sizes() == {name: len(data) for name, data in self.cache.items()}, "Incomplete render")
        files = self.cache.copy()
        files["mix.wav"] = make_wav(self.fmt, files.pop(self.last))
        files.update({source_name(key): data for key, data in self.raw.items()})
        doc = dict(format=FORMAT, history=self.history, rate=self.fmt[0], channels=self.fmt[1],
                   frames=self.frames, sha256={key: sha(data) for key, data in files.items()})
        files["manifest.json"] = encode(dict(doc, revision=sha(encode(doc))))
        return files


def load_voice(path, expected, report):
    report.update(phase="manifest", base=str(path))
    data = read_file(path / "manifest.json", 1 << 20)
    doc = json.loads(data)
    require(type(doc) is dict and doc.get("format") == FORMAT and encode(doc) == data and
            type(doc.get("sha256")) is dict and type(doc.get("revision")) is str, "Invalid voice manifest")
    revision = doc.pop("revision")
    require(sha(encode(doc)) == revision, "Revision digest mismatch")
    report.update(base_revision=revision, expected_revision=expected)
    require(expected is None or expected == revision, "Unexpected revision")
    sources, budget = {}, MAX_RAW
    for digest in sorted(source_ids(doc.get("history"))):
        report.update(phase="source", member=source_name(digest))
        sources[digest] = read_file(path / source_name(digest), min(MAX_FILE, budget))
        budget -= len(sources[digest])
    project = Voice(doc["history"], sources)
    for name, size in project.sizes().items():
        member = "mix.wav" if name == project.last else name
        report.update(phase="cache", member=member)
        payload = read_file(path / member, MAX_FILE if name == project.last else size)
        require(sha(payload) == doc["sha256"].get(member), f"Corrupt {member}")
        if name == project.last:
            fmt, payload = parse_wav(payload)
            require(fmt == project.fmt, "Wrong mix format")
        require(len(payload) == size, "Incomplete cache")
        finite(payload)
        project.cache[name] = payload
    report.pop("member")
    report["phase"] = "integrity"
    files = project.files()
    require(files["manifest.json"] == data, "Wrong metadata or cache inventory")
    check_files(path, files)
    report["base_checked"] = True
    return project, files


def blocks(frames, size):
    for number, start in enumerate(range(0, frames, size)):
        yield number, start, min(frames, start + size)


def block_report(before, after, unit, mask):
    spans = summary(mask)
    proof = retained(before, after, unit, mask)
    return dict(processed_blocks=spans["frames"], reused_blocks=proof["reused_frames"], mask_sha256=sha(mask),
                processed_ranges=spans["ranges"], range_count=spans["range_count"],
                reused_pcm_sha256=proof["reused_pcm_sha256"])


def fade(r, frame):
    if frame < r["fade_in"]:
        return frame / (r["fade_in"] - 1)
    left = r["length"] - frame - 1
    if left < r["fade_out"]:
        return left / (r["fade_out"] - 1)
    return 1.0


def fade_block(r, start, stop, data, channels):
    buf = bytearray(data)
    values = memoryview(buf).cast("f")
    for frame in range(start, stop):
        scale = fade(r, frame)
        if scale != 1:
            for c in range(channels):
                values[(frame - start) * channels + c] *= scale
    return bytes(buf)


def prepare_region(project, old, i):
    r, stride = project.regions[i], project.stride
    raw = project.cut(i)
    earlier = old.cut(i) if old else b""
    key = region_key(i)
    before = old.cache[key] if old else b""
    same_fades = old and all(r[k] == old.regions[i][k] for k in ("fade_in", "fade_out", "length"))
    if same_fades and raw == earlier:
        project.cache[key] = before
        mask = bytearray((r["length"] + project.block - 1) // project.block)
        return dict(region=i + 1, **r, **block_report(before, before, project.block * stride, mask))
    out, mask = bytearray(), bytearray()
    for _, start, stop in blocks(r["length"], project.block):
        span = slice(start * stride, (start + project.block) * stride)
        piece = raw[span]
        hit = piece == earlier[span] and (same_fades or
              all(fade(r, f) == fade(old.regions[i], f) for f in range(start, stop)))
        mask.append(not hit)
        out.extend(before[span] if hit else fade_block(r, start, stop, piece, project.fmt[1]))
    project.cache[key] = bytes(out)
    return dict(region=i + 1, **r, **block_report(before, out, project.block * stride, mask))


def contribution(project, i, start, stop):
    """A region's aligned signal, with zeros outside its half-open interval."""
    r, stride = project.regions[i], project.stride
    lo = max(start, r["start"])
    hi = min(stop, r["start"] + r["length"])
    if lo >= hi:
        return bytes((stop - start) * stride)
    data = project.cache[region_key(i)][(lo - r["start"]) * stride:(hi - r["start"]) * stride]
    return bytes((lo - start) * stride) + data + bytes((stop - hi) * stride)


def mix_block(parts):
    buf = bytearray(len(parts[0]))
    out = memoryview(buf).cast("f")
    lanes = [memoryview(p).cast("f") for p in parts]
    for i in range(len(out)):
        value = 0.0
        for lane in lanes:
            value += lane[i]
        out[i] = value
        require(math.isfinite(out[i]), "Mix overflow")
    return bytes(buf)


def prepare_mix(project, old):
    before = old.cache["dry.f32"] if old else b""
    stride = project.stride
    changed = [i for i, r in enumerate(project.regions) if old and
               (r["start"] != old.regions[i]["start"] or project.cache[region_key(i)] != old.cache[region_key(i)])]
    out, mask = bytearray(), bytearray()
    for _, start, stop in blocks(project.frames, project.block):
        prior = before[start * stride:(start + project.block) * stride]
        hit = len(prior) == (stop - start) * stride and all(
            contribution(project, i, start, stop) == contribution(old, i, start, stop) for i in changed)
        mask.append(not hit)
        if hit:
            out.extend(prior)
        else:
            out.extend(mix_block([contribution(project, i, start, stop) for i in range(len(project.regions))]))
    project.cache["dry.f32"] = bytes(out)
    return dict(**block_report(before, out, project.block * stride, mask),
                changed_frames=summary(difference(before, out, stride)), pcm_sha256=sha(out))


def memory(effect, start, stop, stride, output, envelope, number):
    """Bytes of the incoming state actually read by this block, not a decay estimate."""
    if effect[0] == "compress":
        return bytes(envelope[(number - 1) * stride:number * stride]) if number else bytes(stride)
    if effect[0] == "smooth":
        return bytes(output[(start - 1) * stride:start * stride]) if start else bytes(stride)
    # The delay line is the previous output itself. For delays longer than
    # a block only this slice is consumed now. Recheck later slices on hits.
    delay = effect[1]
    lo, hi = start - delay, min(start, stop - delay)
    prefix = bytes((min(0, hi) - min(0, lo)) * stride)
    return prefix + bytes(output[max(0, lo) * stride:max(0, hi) * stride])


def run_block(data, effect, state, channels):
    """Round every recursive transition to Float32, including the hidden envelope."""
    samples = memoryview(data).cast("f")
    output = bytearray(len(data))
    y = memoryview(output).cast("f")
    kind = effect[0]
    prior = memoryview(state).cast("f")
    env = bytearray(state) if kind == "compress" else bytearray()
    peaks = memoryview(env).cast("f")
    for j, x in enumerate(samples):
        if kind == "compress":
            c = j % channels
            peak = max(abs(x), peaks[c] * effect[2])
            peaks[c] = 0.0 if peak < SILENCE else peak
            value = x if peaks[c] <= effect[1] else x * (effect[1] / peaks[c])
        elif kind == "smooth":
            previous = prior[j] if j < channels else y[j - channels]
            value = (1 - effect[1]) * x + effect[1] * previous
        else:
            lag = effect[1] * channels
            delayed = prior[j] if j < lag else y[j - lag]
            value = x + effect[2] * delayed
        y[j] = 0.0 if abs(value) < SILENCE else value
        require(math.isfinite(y[j]), "Bus overflow")
    return bytes(output), bytes(env)


def render_effect(project, old, i, report):
    effect = project.effects[i]
    key = bus_key(i)
    source = bus_key(i - 1) if i else "dry.f32"
    data = project.cache[source]
    same = old is not None and i < len(old.effects) and old.effects[i] == effect
    before = old.cache.get(key, b"") if old else b""
    previous_env = old.cache.get(env_key(i), b"") if same else b""
    stride, unit = project.stride, project.stride * project.block
    out, env, mask = bytearray(), bytearray(), bytearray()
    causes = dict(new=0, effect=0, shape=0, input=0, state=0, both=0)
    pending = blocks(project.frames, project.block)
    if same and data == old.cache[source]:
        # Deterministic stage, identical initial state, same entire input.
        out, env, mask = before, previous_env, bytearray(project.blocks)
        report["reused_dsp_blocks"] += project.blocks
        pending = ()
    for n, start, stop in pending:
        report.update(active_block=n)
        span = slice(n * unit, (n + 1) * unit)
        samples = data[span]
        incoming = memory(effect, start, stop, stride, out, env, n)
        if not same:
            reason = "effect" if before else "new"
        elif len(before[span]) != len(samples):
            reason = "shape"
        else:
            input_dirty = samples != old.cache[source][span]
            state_dirty = incoming != memory(effect, start, stop, stride, before, previous_env, n)
            reason = ("both" if state_dirty else "input") if input_dirty else ("state" if state_dirty else None)
        mask.append(reason is not None)
        if reason is None:
            out.extend(before[span])
            env.extend(previous_env[n * stride:(n + 1) * stride])
            report["reused_dsp_blocks"] += 1
        else:
            causes[reason] += 1
            rendered, checkpoint = run_block(samples, effect, incoming, project.fmt[1])
            out.extend(rendered)
            env.extend(checkpoint)
            report["dsp_blocks"] += 1
            report["dsp_frames"] += stop - start
    project.cache[key] = bytes(out)
    if effect[0] == "compress":
        project.cache[env_key(i)] = bytes(env)
        final = env[-stride:]
    else:
        length = effect[1] if effect[0] == "comb" else 1
        final = out[-length * stride:]
    report.pop("active_block", None)
    return dict(stage=i + 1, effect=effect, reasons=causes, state_nonzero=any(memoryview(final).cast("f")),
                **block_report(before, out, unit, mask))


def describe(project, report):
    report.update(revision_number=len(project.history), rate=project.fmt[0], channels=project.fmt[1],
                  frames=project.frames, dry_end=project.end, tail=project.frames - project.end,
                  block=project.block, timeline_blocks=project.blocks, bus=project.history[-1]["bus"],
                  total_dsp_blocks=project.blocks * len(project.effects), regions=[], stages=[])


def render(project, old, report):
    describe(project, report)
    report.update(phase="regions", region_blocks=0, dsp_blocks=0, reused_dsp_blocks=0, dsp_frames=0)
    for i in range(len(project.regions)):
        report["active_region"] = i + 1
        row = prepare_region(project, old, i)
        report["region_blocks"] += row["processed_blocks"]
        report["regions"].append(row)
    report.pop("active_region")
    report.update(phase="mix")
    report["mix"] = prepare_mix(project, old)
    report.update(phase="bus", mix_blocks=report["mix"]["processed_blocks"])
    for i in range(len(project.effects)):
        report["active_stage"] = i + 1
        report["stages"].append(render_effect(project, old, i, report))
    report.pop("active_stage")
    output = project.cache[project.last]
    previous = old.cache[old.last] if old else b""
    report.update(pcm_sha256=sha(output), output_delta=summary(difference(previous, output, project.stride)),
                  state_at_cut=any(row["state_nonzero"] for row in report["stages"]),
                  tail_nonzero=any(memoryview(output)[project.end * project.stride:].cast("f")))


def revise(args, old, watched, report):
    if old is None:
        require(1 <= len(args.region) <= MAX_CLIPS, "Expected 1..16 regions")
        sources, regions = {}, []
        for i, (start, name, *cut) in enumerate(args.region, 1):
            report.update(phase="recipe", active_region=i)
            region = dict(zip(FIELDS, map(int, [start, *cut])))
            region["source"] = read_source(name, sources, watched, report)
            regions.append(region)
        history = [dict(bus=args.bus, block=args.block, tail=args.tail, regions=regions)]
    elif args.command == "undo":
        require(len(old.history) > 1, "No earlier version")
        history, sources = old.history[:-1], old.raw
    else:
        sources = old.raw.copy()
        regions = [r.copy() for r in old.regions]
        edits = (("move", ("start",)), ("trim", ("offset", "length")), ("fade", ("fade_in", "fade_out")),
                 ("replace", ("source",)))
        for key, fields in edits:
            seen = set()
            for number, *values in getattr(args, key):
                report.update(phase="recipe", edit=key)
                i = int(number) - 1
                report["active_region"] = i + 1
                require(0 <= i < len(regions) and i not in seen, "Unknown or duplicate region number")
                seen.add(i)
                if key == "replace":
                    regions[i]["source"] = read_source(values[0], sources, watched, report)
                else:
                    regions[i].update(zip(fields, map(int, values)))
        recipe = dict(old.history[-1], regions=regions)
        for key in ("bus", "tail"):
            if getattr(args, key) is not None:
                recipe[key] = getattr(args, key)
        history = old.history if recipe == old.history[-1] else old.history + [recipe]
    report.pop("active_region", None)
    report.pop("edit", None)
    report["phase"] = "validate"
    return Voice(history, sources)


def originals(old, revision, report):
    number = len(old.history) if revision is None else revision
    require(1 <= number <= len(old.history), "Unknown version")
    recipe = old.history[number - 1]
    regions, files = [], {}
    for i, region in enumerate(recipe["regions"], 1):
        name = f"take-{i:02}.wav"
        files[name] = old.raw[region["source"]]
        regions.append(dict(region, name=name))
    report.update(restored_revision=number, regions=regions)
    files["recipe.json"] = encode(dict(recipe, regions=regions))
    return files


def verify(old, files, report):
    fresh = Voice(old.history, old.raw)
    render(fresh, None, report)
    report.update(phase="compare", revision=report["base_revision"], continuous_calls=0)
    rebuilt = fresh.files()
    report["different_files"] = [name for name in files if files[name] != rebuilt[name]]
    # Exercise a different partition too: no checkpoints and no region or block resets.
    data = fresh.cache["dry.f32"]
    different = []
    for i, effect in enumerate(fresh.effects):
        initial = memory(effect, 0, fresh.frames, fresh.stride, b"", b"", 0)
        data, _ = run_block(data, effect, initial, fresh.fmt[1])
        report["continuous_calls"] += 1
        if data != fresh.cache[bus_key(i)]:
            different.append(i + 1)
    mismatch = difference(data, old.cache[old.last], 4)
    report.update(continuous_mismatches=different, compared_samples=len(data) // 4,
                  mismatched_samples=mismatch.count(1))
    require(not different and not any(mismatch) and not report["different_files"], "Cold or continuous mismatch")
    report["bit_exact"] = True


def action(args, report):
    report.update(operation=args.command, phase="preflight", inputs=[])
    if hasattr(args, "dest"):
        args.dest = args.dest.absolute()
        report.update(phase="destination", destination=str(args.dest))
        with directory(args.dest.parent) as fd:
            try:
                os.stat(args.dest.name, dir_fd=fd, follow_symlinks=False)
            except FileNotFoundError:
                pass
            else:
                raise FileExistsError("Destination exists")
    if args.command == "standalone":
        return build_script(args.dest, report)
    watched, base, old, files = [], None, None, None
    if hasattr(args, "base"):
        base = args.base.absolute()
        if hasattr(args, "dest"):
            require(not args.dest.is_relative_to(base), "Destination inside base bundle")
        old, files = load_voice(base, args.expect, report)
    report["phase"] = args.command
    if args.command == "verify":
        verify(old, files, report)
        recheck(watched, base, files, report)
        return {}
    if args.command == "restore":
        output = originals(old, args.revision, report)
    else:
        project = revise(args, old, watched, report)
        if args.command == "inspect":
            describe(project, report)
            recheck(watched, base, files, report)
            return dict(eligible=True, regions=project.regions)
        render(project, old, report)
        output = project.files()
        report.update(revision=json.loads(output["manifest.json"])["revision"], mix_sha256=sha(output["mix.wav"]))

    def prepare(target, fd):
        report.update(phase="write")
        for name, data in output.items():
            report.update(member=name)
            write_new(target / name, data)
        report.pop("member")
        report.update(phase="readback")
        check_files(target, output)
        recheck(watched, base, files, report)
        report.update(phase="publish")
        return dict(published=True, files_written=len(output), bytes_written=sum(map(len, output.values())))

    return publish_output(args.dest, prepare, report, folder=True)


def parser():
    cli = Parser(description=__doc__, allow_abbrev=False,
                 epilog="All lengths and positions are frames. Region numbers start at 1. "
                        "The bus runs after the sum, through the explicit tail cutoff. "
                        "Example: --bus compress:0.4:0.99,smooth:0.5,comb:768:0.25 --tail 4800")
    commands = cli.add_subparsers(dest="command", required=True)
    names = ["inspect", "bake", "edit", "verify", "undo", "restore"]
    if "build_script" in globals():
        names.append("standalone")
    for name in names:
        cmd = commands.add_parser(name, allow_abbrev=False)
        new = name in ("bake", "inspect")
        if new:
            cmd.add_argument("--region", action="append", nargs=6, required=True,
                             metavar=("START", "WAV", "OFFSET", "LENGTH", "FADE_IN", "FADE_OUT"))
            cmd.add_argument("--block", type=int, default=128, choices=BLOCKS)
        elif name != "standalone":
            cmd.add_argument("--base", required=True, type=Path)
            cmd.add_argument("--expect", help="expected SHA-256 revision of the base")
        if new or name == "edit":
            cmd.add_argument("--bus", required=new, help="comma-separated compress:T:R, smooth:M or comb:D:F")
            cmd.add_argument("--tail", type=int, required=new, help="explicit cutoff in frames after last region")
        if name not in ("inspect", "verify"):
            cmd.add_argument("--dest", type=Path, required=True, help="new destination in an existing directory")
        if name == "edit":
            for key, fields in (("move", ("START",)), ("trim", ("OFFSET", "LENGTH")),
                                ("fade", ("FADE_IN", "FADE_OUT")), ("replace", ("WAV",))):
                cmd.add_argument("--" + key, action="append", nargs=1 + len(fields), default=[],
                                 metavar=("REGION", *fields))
        if name == "restore":
            cmd.add_argument("--revision", type=int, help="1-based, default latest")
    return cli


def main(argv=None):
    if argv is None:
        argv = sys.argv[1:]
    report = dict(operation=argv[0] if argv else None, phase="arguments", published=False,
                  dsp_blocks=0, reused_dsp_blocks=0, dsp_frames=0)
    try:
        report.update(action(parser().parse_args(argv), report))
        report.update(status="ok", phase="complete")
        code = 0
    except (ValueError, OSError, OverflowError, RecursionError, KeyboardInterrupt) as error:
        code = 130 if isinstance(error, KeyboardInterrupt) else 2 if isinstance(error, Usage) else 1
        report.update(status="cancelled" if code == 130 else "refused", error_type=type(error).__name__,
                      reason=str(error) or "Interrupted")
    print(json.dumps(report, sort_keys=True, allow_nan=False))
    return code
# END voice runtime


def build_script(dest, report):
    """Produce one relocatable Python script with the same D5 WAV and publication checks."""
    import inspect
    import wav_cache as wav
    from freeze_archive import archive_commit, archive_publish

    source = Path(__file__).read_text(encoding="utf-8")
    top = source[source.index("# SPDX"):source.index("from wav_cache import")]
    runtime = source.split("# BEGIN voice runtime\n", 1)[1].split("# END voice runtime", 1)[0]
    constants = "\n".join(f"{key} = {getattr(wav, key)!r}" for key in
                          ("F32_GUID", "MAX_CLIPS", "MAX_FILE", "MAX_FRAMES", "MAX_HISTORY",
                           "MAX_RAW", "MAX_STAGES", "MAX_WORK"))
    helpers = "\n\n".join(inspect.getsource(fn) for fn in
                          (require, directory, read_file, write_new, archive_commit, archive_publish, publish_output,
                           sha, encode, finite, parse_wav, make_wav, difference, summary, retained, source_name,
                           check_files, wav.fingerprint, read_source, recheck, Usage, Parser))
    script = (f"#!/usr/bin/python3 -ISB\n{top}\nDIR_FLAGS = os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW\n"
              f"{constants}\n{helpers}\n{runtime}\n" 'if __name__ == "__main__":\n    sys.exit(main())\n').encode()
    compile(script, "<d5-voice>", "exec")

    def prepare(target, fd):
        report.update(phase="write")
        require(os.write(fd, script) == len(script) and read_file(target) == script, "Incomplete script")
        os.fchmod(fd, 0o700)
        report.update(phase="publish")
        return dict(published=True, sha256=sha(script))

    return publish_output(dest, prepare, report)


if __name__ == "__main__":
    sys.exit(main())
