# SPDX-License-Identifier: GPL-3.0-or-later
"""Read takes_bwf and split takes_punch examples through the libsndfile calls used by Ardour 9.8.

Run separately on Linux with Python 3 and libsndfile.so.1. No engine or
device is started. See libs/ardour/sndfilesource.cc, get_soundfile_info
and read_unlocked, and the public structs in sndfile.h.
"""
import ctypes as c
from pathlib import Path
import struct
import sys

SFM_READ = 0x10
SFC_GET_BROADCAST_INFO = 0x10F0
CHANNELS, FRAMES, RATE, START = 6, 96003, 48000, 2**32 + 171


class Info(c.Structure):
    _fields_ = [
        ("frames", c.c_int64),
        ("rate", c.c_int),
        ("channels", c.c_int),
        ("format", c.c_int),
        ("sections", c.c_int),
        ("seekable", c.c_int),
    ]


class Broadcast(c.Structure):
    # The C struct has alignment padding before the two words, unlike bext.
    _fields_ = [
        ("text", c.c_char * 338),
        ("low", c.c_uint32),
        ("high", c.c_uint32),
        ("version", c.c_short),
        ("metadata", c.c_char * 254),
        ("length", c.c_uint32),
        ("history", c.c_char * 256),
    ]


sf = c.CDLL("libsndfile.so.1")
sf.sf_open_fd.argtypes = [c.c_int, c.c_int, c.POINTER(Info), c.c_int]
sf.sf_open_fd.restype = c.c_void_p
sf.sf_command.argtypes = [c.c_void_p, c.c_int, c.c_void_p, c.c_int]
sf.sf_seek.argtypes = [c.c_void_p, c.c_int64, c.c_int]
sf.sf_seek.restype = c.c_int64
sf.sf_read_float.argtypes = [c.c_void_p, c.POINTER(c.c_float), c.c_int64]
sf.sf_read_float.restype = c.c_int64
sf.sf_close.argtypes = [c.c_void_p]


def verify(handle, info, channels, length, position, value):
    if (info.frames, info.rate, info.channels) != (length, RATE, channels):
        raise ValueError("unexpected file geometry")
    bext = Broadcast()
    if not sf.sf_command(handle, SFC_GET_BROADCAST_INFO, c.byref(bext), c.sizeof(bext)):
        raise ValueError("missing BWF metadata")
    if (bext.high << 32) + bext.low != position:
        raise ValueError("unexpected time reference")
    # Read in a different period from both the writer and the Rust verifier.
    block = 1009
    samples = (c.c_float * (block * channels))()
    for start in range(0, length, block):
        frames = min(block, length - start)
        count = frames * channels
        if sf.sf_seek(handle, start, SFM_READ) != start:
            raise OSError("seek failed")
        if sf.sf_read_float(handle, samples, count) != count:
            raise OSError("short read")
        for channel in range(channels):
            for i in range(frames):
                f = start + i
                expected = value(f, channel)
                if struct.pack("f", samples[i * channels + channel]) != struct.pack("f", expected):
                    raise ValueError(f"mismatch at frame {f}, channel {channel}")


def check(path, channels, length, position, value):
    info = Info()
    with open(path, "rb") as src:
        handle = sf.sf_open_fd(src.fileno(), SFM_READ, c.byref(info), 0)
        if not handle:
            raise OSError("cannot open test file")
        try:
            verify(handle, info, channels, length, position, value)
        finally:
            sf.sf_close(handle)
    print(f"libsndfile verified {length * channels} samples and BWF position {position}")


def main(path):
    def value(frame, channel):
        if frame % RATE == 0:
            return 1.0
        return ((frame * 13 + channel * 71) % 4096) / 2048 - 1

    check(path, CHANNELS, FRAMES, START, value)


def passes(folder):
    files = sorted(Path(folder).iterdir())
    if len(files) != 5:
        raise ValueError("expected four full passes and one short pass")
    for i, path in enumerate(files):
        if path.name != f"pass-{i + 1:04}.wav" or path.is_symlink() or not path.is_file():
            raise ValueError("unexpected output name or type")

        def value(frame, channel, index=i):
            x = (113 + index * 1307 + frame) / 8192
            return -x if channel else x

        check(path, 2, 500 if i == 4 else 1000, START + 113, value)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--passes":
        passes(sys.argv[2])
    else:
        main(*sys.argv[1:])
