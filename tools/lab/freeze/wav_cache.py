#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""D5 WAV. Reversible clip-local Float32 effects. No sessions, device access or plugin discovery."""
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
from safety import directory, read_file, require, write_new
from freeze_archive import archive_publish


# BEGIN wav runtime
FORMAT = "d5-wav-finite-v1"
MAX_FRAMES = 1_000_000
MAX_FILE = 10 << 20
MAX_RAW = 32 << 20
MAX_WORK = 6_000_000
MAX_CLIPS = 16
MAX_HISTORY = 24
MAX_STAGES = 6
F32_GUID = bytes.fromhex("0300000000001000800000aa00389b71")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(obj):
    return (json.dumps(obj, sort_keys=True, allow_nan=False, separators=(",", ":")) + "\n").encode()


def finite(data):
    require(all(map(math.isfinite, memoryview(data).cast("f"))), "Non-finite Float32 samples")


def parse_wav(data):
    """RIFF only. Metadata is opaque and retained solely in the original file."""
    require(sys.byteorder == "little", "Little-endian samples required")
    require(12 <= len(data) <= MAX_FILE and data[:4] == b"RIFF" and data[8:12] == b"WAVE" and
            struct.unpack_from("<I", data, 4)[0] == len(data) - 8, "Invalid or incomplete RIFF/WAVE")
    pos, chunks, count = 12, {}, 0
    while pos < len(data):
        count += 1
        require(count <= 128 and pos + 8 <= len(data), "Invalid chunk table")
        tag, length = struct.unpack_from("<4sI", data, pos)
        pos += 8
        end = pos + length
        require(end + (length & 1) <= len(data), "Incomplete chunk")
        if tag in (b"fmt ", b"fact", b"data"):
            require(tag not in chunks, "Duplicate WAV chunk")
            chunks[tag] = data[pos:end]
        else:
            require(tag in (b"JUNK", b"PAD ", b"LIST", b"bext", b"iXML", b"PEAK", b"cue ", b"smpl", b"axml"),
                    "Unsupported WAV chunk")
        pos = end + (length & 1)
    fmt = chunks.get(b"fmt ", b"")
    require(len(fmt) in (16, 18, 40), "Unsupported WAV format block")
    code, channels, rate, byte_rate, stride, bits = struct.unpack_from("<HHIIHH", fmt)
    require(channels in (1, 2) and 8000 <= rate <= 192000 and bits == 32 and
            stride == 4 * channels and byte_rate == rate * stride, "Expected mono/stereo 32-bit WAV, 8..192 kHz")
    if code == 0xfffe:
        require(len(fmt) == 40 and fmt[16:20] == struct.pack("<HH", 22, 32) and fmt[24:] == F32_GUID and
                struct.unpack_from("<I", fmt, 20)[0] in (0, 4 if channels == 1 else 3), "Expected Float32 extensible WAV")
    else:
        require(code == 3 and fmt[16:] in (b"", b"\0\0"), "Expected IEEE Float32 WAV")
    pcm = chunks.get(b"data", b"")
    require(0 < len(pcm) <= MAX_FRAMES * stride and len(pcm) % stride == 0, "Invalid or oversized sample data")
    require(b"fact" not in chunks or chunks[b"fact"] == struct.pack("<I", len(pcm) // stride), "Wrong fact length")
    finite(pcm)
    return (rate, channels), pcm


def make_wav(fmt, pcm):
    rate, channels = fmt
    stride = 4 * channels
    body = b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 3, channels, rate, rate * stride, stride, 32)
    body += b"fact" + struct.pack("<II", 4, len(pcm) // stride) + b"data" + struct.pack("<I", len(pcm)) + pcm
    return b"RIFF" + struct.pack("<I", len(body)) + body


def chain(text):
    """Return canonical parameters and exact causal input offsets for each output frame."""
    require(isinstance(text, str) and 0 < len(text) <= 1024, "Invalid chain")
    if text == "dry":
        return []
    effects = []
    for item in text.split(","):
        kind, *params = item.split(":")
        require(kind in ("gain", "clip", "echo", "fir"), "Unsupported effect or unbounded history")
        require(1 <= len(params) <= 16, "Expected 1..16 parameters")
        require(all(re.fullmatch(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?", x)
                    for x in params), "Expected decimal coefficients")
        values = tuple(float(x) for x in params)
        require(all(math.isfinite(x) and abs(x) <= 16 for x in values[1 if kind == "echo" else 0:]),
                "Invalid coefficient")
        if kind == "echo":
            require(len(values) == 2 and params[0].isdigit() and 1 <= values[0] <= 96000,
                    "Expected echo:delay_frames:level")
            taps = ((0, 1.0), (int(values[0]), values[1]))
        elif kind == "fir":
            require(len(values) >= 2 and values[-1] != 0, "Expected fir:c0:c1[:...] with nonzero final tap")
            taps = tuple((i, x) for i, x in enumerate(values) if x)
        else:
            require(len(values) == 1 and (kind != "clip" or values[0] > 0), "Expected gain:factor or clip:ceiling")
            taps = ((0, values[0]),)
        effects.append((kind, taps))
    require(len(effects) <= MAX_STAGES, "Too many effects")
    return effects


def difference(before, after, stride):
    """Byte comparison per frame, including signed zeros and changes in duration."""
    count = max(len(before), len(after)) // stride
    if before == after:
        return bytearray(count)
    return bytearray(before[i:i + stride] != after[i:i + stride] for i in range(0, count * stride, stride))


def summary(mask):
    spans, total, pos = [], 0, 0
    while (start := mask.find(b"\1", pos)) >= 0:
        pos = mask.find(b"\0", start)
        if pos < 0:
            pos = len(mask)
        if total < 12:
            spans.append([start, pos])
        total += 1
    return dict(frames=mask.count(1), ranges=spans, range_count=total)


def stage(pcm, effect, channels, previous, changed):
    kind, taps = effect
    stride = channels * 4
    size = len(pcm) // stride
    frames = size + taps[-1][0]
    if previous is None:
        mask = bytearray(b"\1") * frames
        buf = bytearray(frames * stride)
    else:
        mask = bytearray(frames)
        start = min(frames, len(previous) // stride)
        mask[start:] = b"\1" * (frames - start)
        # One changed input influences only the output frames at its tap offsets.
        for i, flag in enumerate(changed):
            if flag:
                for lag, _ in taps:
                    if i + lag < frames:
                        mask[i + lag] = 1
        buf = bytearray(previous[:frames * stride])
        buf.extend(bytes(frames * stride - len(buf)))
    src, out = memoryview(pcm).cast("f"), memoryview(buf).cast("f")
    for frame, dirty in enumerate(mask):
        if not dirty:
            continue
        for c in range(channels):
            index = frame * channels + c
            if kind == "clip":
                ceiling = taps[0][1]
                value = max(-ceiling, min(ceiling, src[index]))
            elif kind == "gain":
                value = src[index] * taps[0][1]
            else:
                value = 0.0
                for lag, multiplier in taps:
                    if 0 <= frame - lag < size:
                        value += src[index - lag * channels] * multiplier
            out[index] = value
            require(math.isfinite(out[index]), "Float32 overflow in effect")
    return bytes(buf), mask


def source_name(digest):
    return f"source-{digest}.wav"


def stage_name(i, n):
    return f"clip-{i + 1:02}-stage-{n:02}.f32"


def source_ids(history):
    require(type(history) is list and 1 <= len(history) <= MAX_HISTORY, "Invalid or full revision history")
    ids = set()
    for recipe in history:
        require(type(recipe) is list and 1 <= len(recipe) <= MAX_CLIPS and len(recipe) == len(history[0]),
                "Invalid clip count")
        for item in recipe:
            require(type(item) is dict and set(item) == {"start", "source", "chain"} and
                    type(item["start"]) is int and 0 <= item["start"] < MAX_FRAMES and
                    isinstance(item["source"], str) and re.fullmatch("[a-f0-9]{64}", item["source"]), "Invalid clip record")
            chain(item["chain"])
            ids.add(item["source"])
    return ids


class Bundle:
    def __init__(self, history, sources):
        self.history = history
        self.clips = history[-1]
        self.raw, self.audio = {}, {}
        self.fmt = None
        total = 0
        for digest in sorted(source_ids(history)):
            data = sources[digest]
            total += len(data)
            require(total <= MAX_RAW and sha(data) == digest, "Changed source or source size limit exceeded")
            fmt, pcm = parse_wav(data)
            require(self.fmt in (None, fmt), "All clips must have the same rate and channel count")
            self.fmt = fmt
            self.raw[digest], self.audio[digest] = data, pcm
        self.stride = 4 * self.fmt[1]
        self.stages = [[self.audio[c["source"]]] for c in self.clips]
        # History must also fit the bounds when an earlier revision is restored.
        for recipe in history:
            self.frames = self.validate(recipe)
        self.effects = [chain(c["chain"]) for c in self.clips]
        self.mix = None

    def validate(self, recipe):
        frames, work = 0, 0
        for clip in recipe:
            length = len(self.audio[clip["source"]]) // self.stride
            work += length
            for _, taps in chain(clip["chain"]):
                length += taps[-1][0]
                work += length
            frames = max(frames, clip["start"] + length)
        require(frames <= MAX_FRAMES and work <= MAX_WORK, "Timeline or total stage frame limit exceeded")
        return frames

    def files(self):
        files = {source_name(k): v for k, v in self.raw.items()}
        keys = []
        for i, stages in enumerate(self.stages):
            row = []
            key = sha(encode([FORMAT, self.fmt, sha(stages[0])]))
            for n, data in enumerate(stages[1:], 1):
                key = sha(encode([key, self.effects[i][n - 1], sha(data)]))
                row.append(key)
                files[stage_name(i, n)] = data
            keys.append(row)
        files["mix.wav"] = make_wav(self.fmt, self.mix)
        state = dict(format=FORMAT, history=self.history, rate=self.fmt[0], channels=self.fmt[1],
                     frames=self.frames, stages=keys, mix_sha256=sha(files["mix.wav"]))
        files["manifest.json"] = encode(dict(state, revision=sha(encode(state))))
        return files


def retained(before, after, stride, mask):
    """Prove byte equality outside the recomputed spans, including all channels."""
    digest = hashlib.sha256()
    pos = 0
    while (start := mask.find(b"\0", pos)) >= 0:
        pos = mask.find(b"\1", start)
        if pos < 0:
            pos = len(mask)
        run = slice(start * stride, pos * stride)
        require(before[run] == after[run], "Unexpected change outside invalidated frames")
        digest.update(after[run])
    return dict(reused_frames=mask.count(0), reused_pcm_sha256=digest.hexdigest())


def mix(state, previous, mask):
    # Rebuild each changed sum in the original order, including unchanged
    # neighbours. Subtracting an old contribution would lose precision.
    channels = state.fmt[1]
    length = state.frames * state.stride
    buf = bytearray(previous[:length])
    buf.extend(bytes(length - len(buf)))
    sources = [(clip["start"], memoryview(stages[-1]).cast("f"))
               for clip, stages in zip(state.clips, state.stages)]
    out = memoryview(buf).cast("f")
    for frame, dirty in enumerate(mask):
        if not dirty:
            continue
        for c in range(channels):
            value = 0.0
            for start, pcm in sources:
                index = (frame - start) * channels + c
                if 0 <= index < len(pcm):
                    value += pcm[index]
            dest = frame * channels + c
            out[dest] = value
            require(math.isfinite(out[dest]), "Float32 overflow in mix")
    return bytes(buf)


def mark_mix(state, old, i, mask):
    start = state.clips[i]["start"]
    previous = old.clips[i]["start"]
    if start != previous:
        for pos, entry in ((start, state), (previous, old)):
            stop = min(state.frames, pos + len(entry.stages[i][-1]) // state.stride)
            if pos < stop:
                mask[pos:stop] = b"\1" * (stop - pos)
    else:
        changes = difference(old.stages[i][-1], state.stages[i][-1], state.stride)
        for n, flag in enumerate(changes[:state.frames - start]):
            if flag:
                mask[start + n] = 1


def describe(state, report):
    report.update(rate=state.fmt[0], channels=state.fmt[1], frames=state.frames, revision_number=len(state.history),
                  unique_sources=len(state.raw), clips=[], dsp_frames=0, reused_stage_frames=0)
    for i, clip in enumerate(state.clips):
        report["clips"].append(dict(clip=i + 1, **clip, source_frames=len(state.stages[i][0]) // state.stride,
                                    tail_frames=sum(taps[-1][0] for _, taps in state.effects[i]), stages=[]))


def render(state, old, report):
    describe(state, report)
    stride = state.stride
    previous = old.mix if old else b""
    dirty = bytearray(state.frames)
    first = min(state.frames, len(previous) // stride)
    dirty[first:] = b"\1" * (state.frames - first)
    for i, stages in enumerate(state.stages):
        desc = report["clips"][i]
        prior = old.stages[i] if old else []
        changed = difference(prior[0] if prior else b"", stages[0], stride)
        desc["source_delta"] = summary(changed)
        if old:
            desc.update(previous=old.clips[i], removed_stages=max(0, len(prior) - 1 - len(state.effects[i])))
        for n, effect in enumerate(state.effects[i], 1):
            report.update(phase="effect", active_clip=i + 1, active_stage=n)
            before = prior[n] if n < len(prior) else None
            match = before is not None and encode(old.effects[i][n - 1]) == encode(effect)
            if match and not any(changed):
                result, mask = before, bytearray(len(before) // stride)
            else:
                result, mask = stage(stages[-1], effect, state.fmt[1], before if match else None, changed)
            stages.append(result)
            changed = difference(before or b"", result, stride)
            reason = "cold" if not old else "added" if before is None else "effect-change"
            if match:
                reason = "input-change" if any(mask) or len(before) != len(result) else "hit"
            work = summary(mask)
            desc["stages"].append(dict(stage=n, effect=effect[0], reason=reason, frames=len(mask),
                                       processed=work, output_delta=summary(changed),
                                       **retained(before or b"", result, stride, mask)))
            report["dsp_frames"] += work["frames"]
            report["reused_stage_frames"] += len(mask) - work["frames"]
        if old:
            mark_mix(state, old, i, dirty)
    report.pop("active_clip", None)
    report.pop("active_stage", None)
    report["phase"] = "mix"
    if any(dirty):
        state.mix = mix(state, previous, dirty)
    else:
        state.mix = previous[:state.frames * stride]
    report["mix"] = dict(processed=summary(dirty), removed_frames=max(0, len(previous) // stride - state.frames),
                         output_delta=summary(difference(previous, state.mix, stride)), pcm_sha256=sha(state.mix),
                         **retained(previous, state.mix, stride, dirty))


def check_files(folder, files):
    with directory(folder) as fd:
        unseen = set(files)
        with os.scandir(fd) as entries:
            for entry in entries:
                require(entry.name in unseen, "Unexpected bundle file")
                unseen.remove(entry.name)
        require(not unseen, "Missing bundle file")
    for name, data in files.items():
        require(read_file(folder / name, len(data)) == data, f"Changed file {name}")


def load_bundle(folder, expected, report):
    report.update(phase="manifest", base=str(folder))
    manifest = read_file(folder / "manifest.json", 1 << 20)
    doc = json.loads(manifest)
    require(type(doc) is dict and doc.get("format") == FORMAT and encode(doc) == manifest, "Invalid manifest")
    history = doc.get("history")
    ids = source_ids(history)
    require(isinstance(doc.get("revision"), str) and re.fullmatch("[a-f0-9]{64}", doc["revision"]),
            "Invalid revision")
    report.update(base_revision=doc["revision"], expected_revision=expected)
    require(expected is None or expected == doc.get("revision"), "Expected revision mismatch")
    sources, budget = {}, MAX_RAW
    for digest in sorted(ids):
        report.update(phase="source", member=source_name(digest))
        sources[digest] = read_file(folder / source_name(digest), min(MAX_FILE, budget))
        require(sha(sources[digest]) == digest, "Source digest mismatch")
        budget -= len(sources[digest])
    state = Bundle(history, sources)
    report.pop("member")
    for i, stages in enumerate(state.stages):
        for n, (_, taps) in enumerate(state.effects[i], 1):
            size = len(stages[-1]) + taps[-1][0] * state.stride
            name = stage_name(i, n)
            report.update(phase="cache", member=name)
            data = read_file(folder / name, size)
            require(len(data) == size, f"Truncated {name}")
            finite(data)
            stages.append(data)
    report.update(phase="cache", member="mix.wav")
    data = read_file(folder / "mix.wav", MAX_FILE)
    fmt, state.mix = parse_wav(data)
    require(fmt == state.fmt and len(state.mix) == state.frames * state.stride, "Wrong mix format or length")
    report.update(phase="integrity")
    files = state.files()
    require(files["mix.wav"] == data and sha(data) == doc.get("mix_sha256"), "Mix digest or header mismatch")
    report["member"] = "manifest.json"
    recorded = doc.get("stages")
    require(type(recorded) is list and len(recorded) == len(state.stages), "Invalid stage inventory")
    for i, row in enumerate(json.loads(files["manifest.json"])["stages"]):
        require(type(recorded[i]) is list and len(recorded[i]) == len(row), "Incorrect stage count")
        for n, key in enumerate(row):
            if key != recorded[i][n]:
                report["member"] = stage_name(i, n + 1)
                raise ValueError("Stage dependency or audio digest mismatch")
    require(files["manifest.json"] == manifest, "Bundle digest or metadata mismatch")
    report.pop("member")
    check_files(folder, files)
    report["base_checked"] = True
    return state, files


def fingerprint(path):
    with directory(path.parent) as fd:
        meta = os.stat(path.name, dir_fd=fd, follow_symlinks=False)
        return meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns, meta.st_ctime_ns


def read_source(name, sources, watched, report):
    path = Path(name).absolute()
    report.update(phase="input", path=str(path))
    require(path.suffix.lower() == ".wav", "Expected a WAV file")
    initial = fingerprint(path)
    data = read_file(path, MAX_FILE)
    require(initial == fingerprint(path), "Source changed while reading")
    fmt, pcm = parse_wav(data)
    digest = sha(data)
    sources[digest] = data
    require(sum(map(len, sources.values())) <= MAX_RAW, "Source size limit exceeded")
    watched.append((path, initial, digest))
    report["inputs"].append(dict(path=str(path), sha256=digest, rate=fmt[0], channels=fmt[1],
                                  frames=len(pcm) // (4 * fmt[1])))
    report.pop("path")
    return digest


def recheck(watched, base, files, report):
    report.update(phase="recheck")
    if files:
        check_files(base, files)
    for path, initial, digest in watched:
        require(initial == fingerprint(path) and sha(read_file(path, MAX_FILE)) == digest and
                initial == fingerprint(path), f"Source changed during operation: {path}")
    report["inputs_rechecked"] = True


def revise(args, old, watched, report):
    if old is None:
        require(1 <= len(args.clip) <= MAX_CLIPS, "Expected 1..16 clips")
        recipe, sources = [], {}
        for i, (start, name, effects) in enumerate(args.clip, 1):
            report.update(phase="recipe", active_clip=i, requested_chain=effects)
            chain(effects)
            recipe.append(dict(start=int(start), chain=effects, source=read_source(name, sources, watched, report)))
        history = [recipe]
    elif args.command == "undo":
        require(len(old.history) > 1, "No earlier revision")
        history, sources = old.history[:-1], old.raw
    else:
        recipe = [clip.copy() for clip in old.clips]
        sources = old.raw.copy()
        for key, edits in (("chain", args.chain), ("start", args.move), ("source", args.replace)):
            seen = set()
            for number, value in edits:
                report.update(phase="recipe", active_clip=number, edit=key)
                i = int(number) - 1
                report["active_clip"] = i + 1
                report.pop("requested_chain", None)
                require(0 <= i < len(recipe) and i not in seen, "Unknown or duplicate clip index")
                seen.add(i)
                if key == "start":
                    value = int(value)
                elif key == "source":
                    value = read_source(value, sources, watched, report)
                else:
                    report["requested_chain"] = value
                    chain(value)
                recipe[i][key] = value
        history = old.history if recipe == old.clips else old.history + [recipe]
    for key in ("active_clip", "requested_chain", "edit"):
        report.pop(key, None)
    report["phase"] = "validate"
    return Bundle(history, sources)


def originals(old, revision, report):
    number = len(old.history) if revision is None else revision
    require(1 <= number <= len(old.history), "Unknown revision")
    recipe = old.history[number - 1]
    clips, files = [], {}
    for i, clip in enumerate(recipe, 1):
        name = f"clip-{i:02}.wav"
        files[name] = old.raw[clip["source"]]
        clips.append(dict(clip, name=name))
    report.update(restored_revision=number, clips=clips)
    files["recipe.json"] = encode(dict(format=FORMAT, revision_number=number, clips=clips))
    return files


def publish_output(dest, prepare, report, *, folder=False):
    # A Ctrl-C or a close error can cross the rename boundary. Never claim
    # rollback when the exact staged inode is already visible at the destination.
    staged, result = None, {}

    def record(target, fd):
        nonlocal staged, result
        staged = os.fstat(fd)
        result = prepare(target, fd)
        return result

    report["phase"] = "destination"
    try:
        return archive_publish(dest, record, folder=folder)
    except (KeyboardInterrupt, OSError) as exc:
        if staged is not None and report["phase"] == "publish":
            with contextlib.suppress(OSError):
                with directory(dest.parent) as fd:
                    visible = os.stat(dest.name, dir_fd=fd, follow_symlinks=False)
                if os.path.samestat(visible, staged):
                    return dict(result, published=True, destination=str(dest),
                                warnings=[f"Published, durability unknown: {type(exc).__name__}"])
        raise


def action(args, report):
    report.update(operation=args.command, phase="preflight", inputs=[], dsp_frames=0, reused_stage_frames=0)
    if getattr(args, "dest", None) is not None:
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
        old, files = load_bundle(base, args.expect, report)
    report["phase"] = args.command
    if args.command == "restore":
        output = originals(old, args.revision, report)
    elif args.command == "verify":
        fresh = Bundle(old.history, old.raw)
        render(fresh, None, report)
        report.update(phase="compare", revision=report["base_revision"])
        mismatch = difference(old.mix, fresh.mix, old.stride)
        count = len(old.mix) // 4
        peak = energy = 0.0
        if any(mismatch):
            for a, b in zip(memoryview(old.mix).cast("f"), memoryview(fresh.mix).cast("f")):
                peak = max(peak, abs(a - b))
                energy += (a - b) ** 2
        report.update(mix_mismatch=summary(mismatch), compared_samples=count,
                      mismatched_samples=difference(old.mix, fresh.mix, 4).count(1), max_abs_error=peak,
                      rms_error=math.sqrt(energy / count))
        rebuilt = fresh.files()
        report["mismatched_files"] = [name for name in files if files[name] != rebuilt[name]]
        require(not report["mismatched_files"], "Cold render mismatch")
        recheck(watched, base, files, report)
        return dict(bit_exact=True)
    else:
        state = revise(args, old, watched, report)
        if args.command == "inspect":
            describe(state, report)
            recheck(watched, base, files, report)
            return dict(eligible=True)
        render(state, old, report)
        output = state.files()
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


class Usage(ValueError):
    pass


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise Usage(message)


def parser():
    cli = Parser(description=__doc__, allow_abbrev=False,
                 epilog="Use inspect or bake --clip START WAV CHAIN for each clip. "
                        "CHAIN is dry or a comma-separated list of gain:factor, clip:ceiling, "
                        "echo:delay_frames:level and fir:c0:c1[:...]. "
                        "edit and undo write new bundles. verify re-renders. restore extracts the original WAVs.")
    commands = cli.add_subparsers(dest="command", required=True)
    names = ["inspect", "bake", "edit", "verify", "undo", "restore"]
    if "build_script" in globals():
        names.append("standalone")
    for name in names:
        cmd = commands.add_parser(name, allow_abbrev=False)
        if name in ("bake", "inspect"):
            cmd.add_argument("--clip", action="append", nargs=3, required=True, metavar=("START", "WAV", "CHAIN"),
                             help="repeat per clip, start in frames, e.g. 0 take.wav gain:0.5,echo:64:0.2 or dry")
        elif name != "standalone":
            cmd.add_argument("--base", required=True, type=Path)
            cmd.add_argument("--expect", help="expected SHA-256 revision of the base")
        if name not in ("inspect", "verify"):
            cmd.add_argument("--dest", type=Path, required=True, help="new path in an existing local directory")
        if name == "edit":
            for key, value in (("chain", "EFFECTS"), ("replace", "WAV"), ("move", "START")):
                cmd.add_argument("--" + key, action="append", nargs=2, default=[], metavar=("CLIP", value),
                                 help="repeat for distinct clips, numbered from 1")
        if name == "restore":
            cmd.add_argument("--revision", type=int, help="1-based, default latest")
    return cli


def main(argv=None):
    if argv is None:
        argv = sys.argv[1:]
    report = dict(operation=argv[0] if argv else None, phase="arguments", published=False, dsp_frames=0)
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
# END wav runtime


def build_script(dest, report):
    """Ship one isolated standard-library script, without importing the host at the destination."""
    import inspect
    from freeze_archive import archive_commit

    source = Path(__file__).read_text(encoding="utf-8")
    top = source[source.index("# SPDX"):source.index("from safety import")]
    runtime = source.split("# BEGIN wav runtime\n", 1)[1].split("# END wav runtime", 1)[0]
    helpers = "\n\n".join(inspect.getsource(fn) for fn in
                          (require, directory, read_file, write_new, archive_commit, archive_publish))
    script = (f"#!/usr/bin/python3 -ISB\n{top}\nDIR_FLAGS = os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW\n{helpers}\n{runtime}\n"
              'if __name__ == "__main__":\n    sys.exit(main())\n').encode()
    compile(script, "<d5-wav>", "exec")

    def prepare(target, fd):
        report.update(phase="write")
        require(os.write(fd, script) == len(script) and read_file(target) == script, "Incomplete script")
        os.fchmod(fd, 0o700)
        report.update(phase="publish")
        return dict(published=True, sha256=sha(script))

    return publish_output(dest, prepare, report)


if __name__ == "__main__":
    sys.exit(main())
