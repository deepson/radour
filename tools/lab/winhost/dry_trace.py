# SPDX-License-Identifier: GPL-3.0-or-later
"""Decode the counter in dry_input.c, independently of JACK XRUN events."""
import math

PERIOD = 524287
SCALE = 1048576


def inspect(samples):
    """Report observable phase changes. A shift changes every subsequent
    expected value, so mismatched sample count is not the number of lost frames.
    The direction is unambiguous for jumps shorter than half the counter period.
    """
    if not samples:
        raise ValueError("empty dry WAV")
    first = prev = None
    wrong = invalid = zeros = forward = backward = runs = 0
    events = []
    for i, sample in enumerate(samples):
        x = sample * SCALE
        if not (math.isfinite(x) and 1 <= x <= PERIOD and x == int(x)):
            invalid += 1
            zeros += x == 0
            wrong += 1
            if prev is None and not i or prev is not None and prev[0] == i-1:
                runs += 1
                if len(events) < 8:
                    events.append(dict(at=i, invalid=True))
            continue
        x = int(x)
        if first is None:
            first = (x - 1 - i) % PERIOD
        wrong += x != (first + i) % PERIOD + 1
        if prev is not None:
            # Account for intervening silence instead of counting those
            # locations twice as both invalid data and a forward shift.
            delta = (x - prev[1] - (i - prev[0]) + PERIOD//2) % PERIOD - PERIOD//2
            if delta:
                forward += max(0, delta)
                backward += max(0, -delta)
                if len(events) < 8:
                    events.append(dict(at=i, shift=delta))
        prev = (i, x)
    return dict(samples=len(samples), wrong=wrong, invalid=invalid, zeros=zeros, invalid_runs=runs,
                forward=forward, backward=backward, events=events)
