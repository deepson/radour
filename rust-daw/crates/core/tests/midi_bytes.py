"""Independent byte oracle for CLI note edits, using only the standard library."""
import random
import subprocess
import sys
import tempfile
from pathlib import Path


def chunk(tag, payload):
    return tag + len(payload).to_bytes(4, "big") + payload


def vlq(ticks):
    result = bytes([ticks % 128])
    while ticks >= 128:
        ticks //= 128
        result = bytes([128 | (ticks % 128)]) + result
    return result


def song(start, length, channel, key, attack, release):
    header = chunk(b"MThd", bytes.fromhex("0001 0003 0060 feed"))
    extra = chunk(b"FORK", bytes(range(256)))
    # Untouched tracks retain running status and trailing silence.
    other = chunk(b"MTrk", bytes.fromhex("00 9a 48 7f 01 48 00 8f 00 ff 2f 00"))
    events = [
        (0, bytes.fromhex("c3 05")),
        (128, bytes.fromhex("ff 71 03 00 fe ff")),
        (12345, bytes.fromhex("b5 40 7f")),
        (100000, bytes.fromhex("f7 02 f8 fa")),
        (start, bytes([144 + channel, key, attack])),
        (start + length, bytes([128 + channel, key, release])),
    ]
    data = b""
    last = 0
    for tick, body in sorted(events, key=lambda event: event[0]):
        data += vlq(tick - last) + body
        last = tick
    data += vlq(max(0, 200000 - last)) + bytes.fromhex("ff 2f 00")
    return header + extra + other + extra + chunk(b"MTrk", data) + extra + other + extra


def verify(exe, root):
    rng = random.Random(626851)
    src = root / "in.mid"
    src.write_bytes(song(10, 80, 1, 2, 3, 4))
    for i in range(64):
        args = (
            rng.randrange(1, 192000), rng.randrange(1, 999999), i % 16,
            rng.randrange(128), rng.randrange(1, 128), rng.randrange(128),
        )
        out = root / f"out-{i}.mid"
        subprocess.run([exe, "set", src, out, "1", "1", *map(str, args)], check=True)
        if out.read_bytes() != song(*args):
            raise ValueError(f"SMF mismatch at iteration {i}, parameters {args}")
    print("OK: 64 independent SMF byte comparisons")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        verify(sys.argv[1], Path(directory))
