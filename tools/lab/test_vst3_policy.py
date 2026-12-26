#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Native stereo VST3 parameter automation, Bridge refusal and recall on Linux."""
import argparse
import base64
import math
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import uuid
from xml.etree import ElementTree as ET

import test_guard_vst3 as base

HERE = Path(__file__).resolve().parent
TARGET = "4441574C414247554152445653543332"
NEIGHBOUR = base.IDS[0]
FRAMES = 32768


def build(root, tmp):
    base.build_driver(root, tmp, "test_vst3_policy.cc")
    bundle = tmp / "vst3/PointsV3.vst3/Contents/x86_64-linux"
    bundle.mkdir(parents=True)
    lib = bundle / "PointsV3.so"
    env = dict(PATH=os.environ["PATH"], LC_ALL="C", HOME=str(tmp), TMPDIR=str(tmp))
    subprocess.run(["c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared",
                    "-O1", "-Wl,-z,defs", "-I", root / "libs/vst3", HERE / "test_vst3_policy_module.cc",
                    "-o", lib], cwd=tmp, env=env, check=True)
    os.utime(lib, (1, 1))


def configure(root, tmp):
    cmd = base.isolated(root, tmp)
    cmd[cmd.index("LV2_PATH") + 1] = "/test/empty"
    for item in ("fst/ardour-vst3-scanner", "vfork/ardour-exec-wrapper"):
        cmd[-1:-1] = ["--ro-bind", root / "build/libs" / item, "/engine/" + item]
    return cmd


def invoke(tmp, cmd, phase, source, target):
    blocked = phase in ("missing", "again")
    ini = tmp / "config/dawlab9/plugin-hosts.ini"
    ini.parent.mkdir(parents=True, exist_ok=True)
    data = (f"[Policy]\nversion=1\ngeneration={uuid.uuid4()}\n\n[Defaults]\nhost=Bridge\n"
            "wine=\nprefix=\ndxvk=false\nvkd3d=false\n")
    for uid in (TARGET, NEIGHBOUR):
        mode = "Bridge" if uid == TARGET and blocked else "InProcess"
        data += f"\n[Plugin VST3 {base64.b64encode(uid.encode()).decode()}]\nhost={mode}\n"
    ini.write_text(data)
    events = tmp / "events"
    events.write_text("")
    run = subprocess.run(cmd + [phase, source, target], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                         timeout=40, encoding="utf-8", errors="replace")
    log = run.stdout
    trace = [line.split() for line in events.read_text().splitlines()]
    if (run.returncode or f"POLICY_OK {phase}" not in log or "CRITICAL" in log
            or "failed to load chunk-data" in log or "has no trash collector" in log):
        raise RuntimeError(f"{phase} rc={run.returncode}\n{log}\n{trace}")
    pid, first = trace[0]
    assert first == "driver.start"
    if phase == "scan":
        assert trace[-1] == [pid, "driver.catalog"]
        assert all(process != pid for process, _ in trace[1:-1]), trace
        assert sorted(event for _, event in trace if event.endswith(".create")) == ["points.create", "vst3.create"]
        return
    assert trace[1] == [pid, "driver.catalog"] and all(process == pid for process, _ in trace)
    assert log.count(f"DAW Lab [BridgeUnavailable] VST3 {TARGET}") == int(blocked), log
    markers = [event for _, event in trace[2:]]
    assert markers.count("vst3.create") == 1, trace
    if blocked:
        assert not any(e.startswith("points.") for e in markers), trace
    else:
        assert markers.count("points.create") == 1, trace


def snapshot(tmp, name):
    tree = ET.parse(tmp / f"Policy/{name}.ardour")
    target, neighbour = tree.findall("Routes/Route[@name='Dub']/Processor[@unique-id]")
    assert target.get("unique-id") == TARGET and neighbour.get("unique-id") == NEIGHBOUR
    assert target.get("type") == neighbour.get("type") == "vst3"
    assert target.get("active") == ("0" if name in ("Disabled", "Bypass") else "1")
    assert neighbour.get("active") == "1"
    assert neighbour.find("vst3/Port").attrib == {"id": "42", "value": "0.25" if name == "Missing" else "0.5"}
    assert target.find("vst3/Port").get("id") == "73"
    automation = target.find("Automation/AutomationList")
    assert automation.get("automation-id") == "parameter-0" and automation.get("state") == "Play"
    assert automation.get("time-domain") == "AudioTime" and automation.get("interpolation-style") == "Linear"
    # Audio time is serialized as superclock ticks (282240000 / 48000).
    events = [(0, .25), (4095, .25), (4096, .75), (16383, .75), (16384, .5), (FRAMES - 1, .5)]
    assert automation.findtext("events").split() == [v for i, g in events for v in (f"a{i * 5880}", str(g))]
    chunk = base64.b64decode(target.findtext("vst3/chunk"), validate=True)
    magic, version, uid, toc = struct.unpack_from("<4sI32sQ", chunk)
    assert (magic, version, uid) == (b"VST3", 1, TARGET.encode())
    assert struct.unpack_from("<4sI4sQQ", chunk, toc) == (b"List", 2, b"Comp", 48, 28)
    state = struct.unpack_from("<4sfiiiff", chunk, 48)
    assert state[0] == b"POS7"
    if name in ("Seed", "Missing", "Again", "Disabled"):
        assert state[1] == .25 and target.find("vst3/Port").get("value") == "0.25"
    if name not in ("Rendered", "Back"):
        assert state[2:] == (-1, -1, -1, -1, -1), state
    return (target.get("id"), neighbour.get("id"), automation.get("id")), target, state[2:]


def check_audio(wet, dry, probe):
    # Compare against bypass to cancel the session's default region fades.
    # Require both channels to carry the expected *nonzero* signal.
    fmt = f"<{2 * FRAMES}f"
    bypass = struct.unpack(fmt, dry)
    active = struct.unpack(fmt, wet)
    errors = 0
    known = True
    for ch, level in enumerate((.125, -.25)):
        for i in range(FRAMES):
            j = ch * FRAMES + i
            assert math.isfinite(bypass[j]) and math.isfinite(active[j])
            if 1024 <= i < 6144:
                assert abs(bypass[j]) >= abs(level) * .9
            if 6144 <= i < 30000:
                assert abs(bypass[j] - level) < 1e-6, (ch, i, bypass[j], level)
            expected = .25 if i < 4096 else .75 if i < 16384 else .5
            if abs(active[j] - expected * bypass[j]) > 1e-7:
                errors += 1
            early = .75 if i < 8192 else .5
            if abs(active[j] - early * bypass[j]) > 1e-7:
                known = False
    count, first, last, v1, v2 = probe
    print(f"first 8192 frames: points={count} first={first}/{v1} last={last}/{v2} "
          f"PCM mismatches={errors}/{2 * FRAMES}")
    if not errors and 0 <= first <= last < 8192 and count >= 1:
        return True
    # A new regression should also fail the diagnostic (non-strict) run.
    assert known and probe == (1, 0, 0, .75, .75), (errors, probe)
    print("FINDING offline VST3 automation: gain .75 at 0 instead of 4096, .5 at 8192 instead of 16384")
    return False


# All render starts are absolute session samples. A and B have an internal
# step and a different value at the first sample of the following block.
ORIGIN = 8192
STEPS = [(0, .25), (128, .75), (256, .375), (384, .625), (512, .5),
         (1024, .75), (1536, .25), (2048, .5), (4096, .75), (8192, .125),
         (12288, .625), (16384, .5), (16512, .875), (16640, .375)]


def block_plan():
    for n in (256, 1024, 8192):
        for label, offset in (("A", 0), ("B", n), ("repeat-B", n), ("back-A", 0), ("seek", 41)):
            yield label, ORIGIN + offset, (n,)
    yield "continuous", ORIGIN, (8192, 8192, 256)


def read_blocks(path, plan, active):
    lines = iter(path.read_text().splitlines())
    trace = []
    for i, (_, _, shape) in enumerate(plan):
        header = tuple(map(int, next(lines).split()))
        expected = shape if active else ()
        assert header == (i, len(expected)), (path, header, expected)
        blocks = []
        for n in expected:
            frames, initial, count, *pairs = next(lines).split()
            assert int(frames) == n and len(pairs) == 2 * int(count), (path, n, frames, pairs)
            blocks.append((float(initial), [(int(o), float(v)) for o, v in zip(pairs[::2], pairs[1::2])]))
        trace.append(blocks)
    assert next(lines, None) is None
    return trace


def compare_block(label, kind, start, n, probe, pcm, reference, offset, frames):
    initial, points = probe
    bad = [0, 0]
    first = []
    queue_bad = 0
    value = initial
    cursor = 0
    invalid = not math.isfinite(initial) or any(
        not 0 <= t < n or not math.isfinite(v) or (i and t <= points[i - 1][0])
        for i, (t, v) in enumerate(points))
    for j in range(n):
        while cursor < len(points) and points[cursor][0] == j:
            value = points[cursor][1]
            cursor += 1
        expected = next(g for at, g in reversed(STEPS) if at <= start + j - ORIGIN)
        queue_bad += value != expected
        for ch in range(2):
            k = ch * frames + offset + j
            wanted = reference[k] * expected
            if not abs(pcm[k] - wanted) <= 1e-7:  # Also reject NaN.
                if not bad[ch]:
                    first.append(f"{'LR'[ch]}@{start + j}={pcm[k]:g} expected={wanted:g}")
                bad[ch] += 1
    if invalid or queue_bad or any(bad):
        print(f"BLOCK FAIL {kind} {label} start={start} n={n} PCM L/R={bad} {' '.join(first)} "
              f"queue_bad={queue_bad} invalid_offsets={invalid} initial={initial} points={points}", flush=True)
        return False
    return True


def check_blocks(tmp, plan):
    modes = ("raw", "neighbour", "target", "chain")
    traces = {mode: read_blocks(tmp / f"blocks-{mode}.trace", plan, mode in ("target", "chain"))
              for mode in modes}
    failures = 0
    checked = 0
    previous = {}
    repeat_ok = True
    for i, (label, start, shape) in enumerate(plan):
        frames = sum(shape)
        audio = {mode: struct.unpack(f"<{2 * frames}f", (tmp / f"blocks-{mode}-{i}.f32").read_bytes())
                 for mode in modes}
        for ch, level in enumerate((.25, -.5)):
            for j in range(frames):
                k = ch * frames + j
                raw = audio["raw"][k]
                assert raw == level and audio["neighbour"][k] == raw * .5, (
                    label, ch, start + j, raw, audio["neighbour"][k])
        key = (start, shape)
        if key in previous:
            for mode in modes:
                if audio[mode] != previous[key][mode]:
                    print(f"REPEAT FAIL {mode} {label} start={start} n={frames} trace={traces[mode][i]}")
                    repeat_ok = False
        previous[key] = audio
        offset = 0
        for b, n in enumerate(shape):
            for mode, reference in (("target", "raw"), ("chain", "neighbour")):
                ok = compare_block(label, mode, start + offset, n, traces[mode][i][b],
                                   audio[mode], audio[reference], offset, frames)
                failures += not ok
                checked += 1
            offset += n
    print(f"PASS raw and unchanged neighbour controls, {len(plan)} windows each, stereo")
    print(f"VST3 timing: {checked - failures}/{checked} active stereo blocks pass "
          "(256, 1024, 8192, repeat, seek, continuous tail)", flush=True)
    return not failures and repeat_ok


def render_blocks(tmp, cmd):
    plan = list(block_plan())
    (tmp / "block-plan").write_text("".join(f"{start} {sum(shape)}\n" for _, start, shape in plan))
    seed = tmp / "Policy/Seed.ardour"
    original = seed.read_bytes()
    for mode in ("raw", "neighbour", "target", "chain"):
        invoke(tmp, cmd, "blocks-" + mode, "Seed", "Unused")
    assert seed.read_bytes() == original
    return check_blocks(tmp, plan)


def verify(root, tmp, strict=False, blocks_only=False, linear_only=False):
    cmd = configure(root, tmp)
    invoke(tmp, cmd, "scan", "Policy", "Seed")
    cache = tmp / "cache/dawlab9/vst"
    entries = {p.name: p.read_bytes() for p in cache.glob("*.v3i")}
    assert len(entries) == 2
    assert {ET.fromstring(data).find("VST3Info").get("uid") for data in entries.values()} == {TARGET, NEIGHBOUR}

    invoke(tmp, cmd, "seed", "Policy", "Seed")
    ids, _, _ = snapshot(tmp, "Seed")
    assert None not in ids and len(set(ids)) == 3
    if linear_only:
        from test_vst3_policy_linear import render_ramps
        timing = render_ramps(tmp, lambda phase: invoke(tmp, cmd, phase, "Seed", "Unused"), read_blocks)
    else:
        timing = render_blocks(tmp, cmd) if strict or blocks_only else True
    if blocks_only or linear_only:
        assert entries == {p.name: p.read_bytes() for p in cache.glob("*.v3i")}
        return timing
    # Inject a future, uninterpreted child into a copy. The missing processor
    # must preserve the entire subtree even while the neighbour is edited.
    tree = ET.parse(tmp / "Policy/Seed.ardour")
    target = tree.find(f"Routes/Route[@name='Dub']/Processor[@unique-id='{TARGET}']")
    ET.SubElement(target, "FutureState", version="9").text = "озвучка 42"
    expected = ET.canonicalize(ET.tostring(target), strip_text=True)
    tree.write(tmp / "Policy/Opaque.ardour", encoding="utf-8", xml_declaration=True)

    audio, diagnostics = {}, {}
    for phase, source, name in [
        ("wet", "Seed", "Rendered"), ("missing", "Opaque", "Missing"), ("again", "Missing", "Again"),
        ("disable", "Again", "Disabled"), ("dry", "Disabled", "Bypass"), ("enable", "Bypass", "Enabled"),
        ("wet", "Enabled", "Back"),
    ]:
        invoke(tmp, cmd, phase, source, name)
        current, target, probe = snapshot(tmp, name)
        assert current == ids, (name, current, ids)
        if phase in ("missing", "again"):
            assert ET.canonicalize(ET.tostring(target), strip_text=True) == expected
        if phase in ("wet", "dry", "missing", "again"):
            pcm = tmp / "render.f32"
            audio[name] = pcm.read_bytes()
            pcm.unlink()
            diagnostics[name] = probe
    assert entries == {p.name: p.read_bytes() for p in cache.glob("*.v3i")}
    # The live gain after the stereo stub halves the signal, then returns
    # to the same level as the later, explicitly bypassed target.
    assert audio["Again"] == audio["Bypass"]
    fmt = f"<{2 * FRAMES}f"
    reduced = struct.unpack(fmt, audio["Missing"])
    assert all(2 * a == b for a, b in zip(reduced, struct.unpack(fmt, audio["Again"])))
    assert audio["Back"] == audio["Rendered"]
    assert diagnostics["Back"] == diagnostics["Rendered"]
    print("PASS external VST3 scan, cache, per-ID host, two stub saves, neighbour, chunk and six Play points")
    accurate = check_audio(audio["Rendered"], audio["Bypass"], diagnostics["Rendered"])
    print("PASS hard bypass, neighbour stereo PCM, reactivation and identical re-render")
    return accurate and timing


def main():
    if not __debug__:
        raise RuntimeError("Run without python -O")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=HERE.parents[1],
                        help="read-only source tree with a matching Waf build")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--strict-automation", action="store_true",
                      help="require correct timing in both the recall test and the block matrix")
    mode.add_argument("--strict-blocks", action="store_true",
                      help="run only the strict 256/1024/8192-frame matrix after scan and seed")
    mode.add_argument("--strict-linear", action="store_true",
                      help="compare continuous automation with Steinberg interpolation and sample-and-hold")
    args = parser.parse_args()
    root = args.source.resolve()
    before = base.fingerprint(root)
    print(f"libardour SHA256 {before}", flush=True)
    with tempfile.TemporaryDirectory(prefix="vst3-policy-", dir="/tmp") as work:
        tmp = Path(work)
        build(root, tmp)
        accurate = verify(root, tmp, args.strict_automation, args.strict_blocks, args.strict_linear)
    assert before == base.fingerprint(root), "libardour changed during the test"
    if accurate:
        print("PASS sample-accurate offline automation")
    elif args.strict_automation or args.strict_blocks or args.strict_linear:
        raise SystemExit("FAIL sample-accurate offline automation")


if __name__ == "__main__":
    main()
