# SPDX-License-Identifier: GPL-3.0-or-later
"""Continuous automation acceptance for test_vst3_policy.py --strict-linear."""
from bisect import bisect_left
import math
import struct

# Absolute session samples. No adjacent-sample steps on this curve.
KNOTS = [(0, .25), (8192, .25), (8320, .875), (8448, .375), (8733, .8125),
         (9216, .125), (12288, .75), (16384, .5), (20480, .125),
         (24576, .625), (24832, .25), (32767, .25)]
PLAN = [
    ("first", 8192, (256,)), ("next", 8448, (256,)),
    ("seek", 8233, (1024,)), ("repeat", 8233, (1024,)),
    ("gui-off", 11000, (256,)), ("gui", 8233, (256,)),
    ("preset-off", 10500, (256,)), ("preset", 8192, (256,)), ("match", 8192, (256,)),
    ("single", 9216, (1,)), ("tiny", 9217, (2,)),
    ("continuous", 8192, (8192, 8192, 256)), ("rewind", 8192, (256,)),
    ("flat", 6400, (256,)), ("corner", 8192, (256,)),
]
EPS = 1e-7


def line(points, x):
    # Evaluate at the absolute position, independently of the DSP's iteration.
    i = bisect_left(points, (x,))
    if i == len(points):
        return points[-1][1]
    b, y = points[i]
    if x == b:
        return y
    a, z = points[i - 1]
    return (z * (b - x) + y * (x - a)) / (b - a)


def expected(action, frame):
    return .9375 if action in ("gui-off", "preset-off") else line(KNOTS, frame)


def models(probe, n):
    initial, points = probe
    knots = [(-1, initial)] + points
    held = initial
    cursor = 0
    for j in range(n):
        if cursor < len(points) and points[cursor][0] == j:
            held = points[cursor][1]
            cursor += 1
        yield line(knots, j), held


def check_points(action, start, n, probe):
    initial, points = probe
    assert math.isfinite(initial)
    offsets = [t for t, _ in points]
    assert offsets == sorted(set(offsets)) and all(0 <= t < n for t in offsets), probe
    for t, value in points:
        assert abs(value - expected(action, start + t)) <= EPS, (action, start, n, t, value, probe)
    if action == "gui-off":
        assert points == [(0, .9375)], probe
    if action in ("gui", "preset"):
        assert offsets and offsets[0] == 0, (action, probe)
    if action in ("gui-off", "preset-off", "flat"):
        return
    # The origin may be implicit. Its value is checked against the first
    # rendered sample even if the host omitted the zero offset.
    corners = {at - start for at, _ in KNOTS if start < at < start + n}
    if n > 1:
        corners.add(n - 1)
    assert set(offsets) - {0} == corners, (action, start, n, probe, corners)


def check_ramps(tmp, read_blocks):
    modes = ("bypass", "hold", "linear")
    traces = {mode: read_blocks(tmp / f"ramp-{mode}.trace", PLAN, mode != "bypass") for mode in modes}
    failures = 0
    samples = 0
    wrong = [0, 0]
    max_pcm = [0., 0.]
    max_model = [0., 0.]
    max_gain = max_last = max_good = max_hold_delta = 0.
    first_pcm, last_pcm = [0., 0.], [0., 0.]
    previous = None
    for i, (action, origin, shape) in enumerate(PLAN):
        frames = sum(shape)
        audio = {mode: struct.unpack(f"<{2 * frames}f", (tmp / f"ramp-{mode}-{i}.f32").read_bytes())
                 for mode in modes}
        if action == "repeat":
            assert previous == audio, "seek and repeat must yield identical PCM"
        previous = audio
        offset = 0
        for b, n in enumerate(shape):
            start = origin + offset
            linear, hold = (traces[mode][i][b] for mode in ("linear", "hold"))
            for probe in (linear, hold):
                check_points(action, start, n, probe)
            assert linear[1] == hold[1], (action, start, linear, hold)
            first_bad = None
            block_max = 0.
            for j, ((interpolated, _), (_, held)) in enumerate(zip(models(linear, n), models(hold, n))):
                wanted = expected(action, start + j)
                err = abs(interpolated - wanted)
                block_max = max(block_max, err)
                max_gain = max(max_gain, err)
                max_hold_delta = max(max_hold_delta, abs(held - wanted))
                if j == n - 1:
                    max_last = max(max_last, err)
                for ch, level in enumerate((.125, -.25)):
                    k = ch * frames + offset + j
                    assert audio["bypass"][k] == level, (action, ch, k, audio["bypass"][k])
                    for m, (mode, gain) in enumerate((("linear", interpolated), ("hold", held))):
                        residual = abs(audio[mode][k] - level * gain)
                        assert residual <= EPS, (mode, action, start, j, ch, residual, traces[mode][i][b])
                        max_model[m] = max(max_model[m], residual)
                    delta = abs(audio["linear"][k] - level * wanted)
                    max_pcm[ch] = max(max_pcm[ch], delta)
                    if j == 0:
                        first_pcm[ch] = max(first_pcm[ch], delta)
                    if j == n - 1:
                        last_pcm[ch] = max(last_pcm[ch], delta)
                    wrong[ch] += delta > EPS
                    if first_bad is None and (err > EPS or delta > EPS):
                        first_bad = (j, wanted, interpolated)
            if first_bad is not None:
                failures += 1
                print(f"LINEAR FAIL {action} start={start} n={n} first(offset,want,got)={first_bad} "
                      f"max_gain_error={block_max:.10g} initial={linear[0]} points={linear[1]}", flush=True)
            else:
                max_good = max(max_good, block_max)
            samples += n
            offset += n
    assert max_hold_delta > .5, "the hold control must distinguish the two algorithms"
    blocks = sum(len(shape) for _, _, shape in PLAN)
    print(f"PASS bypass, preset recall, controller edit, offsets, seek repeat and both DSP models "
          f"(max PCM residual linear/hold={max_model})")
    print(f"Linear envelope: {blocks - failures}/{blocks} blocks, {samples} samples/channel, "
          f"PCM errors L/R={wrong}, max PCM L/R={max_pcm}")
    print(f"PCM edge errors L/R: first={first_pcm} last={last_pcm}")
    print(f"Gain: max error={max_gain:.10g} last frame={max_last:.10g} passing blocks={max_good:.10g} "
          f"hold vs line={max_hold_delta:.10g}", flush=True)
    return not failures


def render_ramps(tmp, run, read_blocks):
    seed = tmp / "Policy/Seed.ardour"
    original = seed.read_bytes()
    (tmp / "ramp-plan").write_text("".join(f"{start} {sum(shape)} {label}\n" for label, start, shape in PLAN))
    run("ramp-presets")
    for name, gain in (("Start", .25), ("Loud", .9375)):
        preset = tmp / f"home/.vst3/presets/DAWLab/PointsV3/{name}.vstpreset"
        data = preset.read_bytes()
        assert data[:4] == b"VST3" and struct.unpack_from("<4sf", data, 48) == (b"POS7", gain)
    for mode in ("bypass", "linear", "hold"):
        run("ramp-" + mode)
    assert seed.read_bytes() == original
    return check_ramps(tmp, read_blocks)
