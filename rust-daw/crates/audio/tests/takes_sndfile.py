# SPDX-License-Identifier: GPL-3.0-or-later
"""Read the takes_bwf example through the libsndfile calls used by Ardour 9.8.

Run separately on Linux with Python 3 and libsndfile.so.1. No engine or
device is started. See libs/ardour/sndfilesource.cc, get_soundfile_info
and read_unlocked, and the public structs in sndfile.h.
"""
import ctypes as c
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


def verify(handle, info):
    if (info.frames, info.rate, info.channels) != (FRAMES, RATE, CHANNELS):
        raise ValueError("unexpected file geometry")
    bext = Broadcast()
    if not sf.sf_command(handle, SFC_GET_BROADCAST_INFO, c.byref(bext), c.sizeof(bext)):
        raise ValueError("missing BWF metadata")
    if (bext.high << 32) + bext.low != START:
        raise ValueError("unexpected time reference")
    # Read in a different period from both the writer and the Rust verifier.
    block = 1009
    samples = (c.c_float * (block * CHANNELS))()
    for start in range(0, FRAMES, block):
        frames = min(block, FRAMES - start)
        count = frames * CHANNELS
        if sf.sf_seek(handle, start, SFM_READ) != start:
            raise OSError("seek failed")
        if sf.sf_read_float(handle, samples, count) != count:
            raise OSError("short read")
        for channel in range(CHANNELS):
            for i in range(frames):
                f = start + i
                expected = 1.0 if f % RATE == 0 else ((f * 13 + channel * 71) % 4096) / 2048 - 1
                if struct.pack("f", samples[i * CHANNELS + channel]) != struct.pack("f", expected):
                    raise ValueError(f"mismatch at frame {f}, channel {channel}")


def main(path):
    info = Info()
    with open(path, "rb") as src:
        handle = sf.sf_open_fd(src.fileno(), SFM_READ, c.byref(info), 0)
        if not handle:
            raise OSError("cannot open test file")
        try:
            verify(handle, info)
        finally:
            sf.sf_close(handle)
    print(f"libsndfile verified {FRAMES * CHANNELS} samples and BWF position {START}")


if __name__ == "__main__":
    main(*sys.argv[1:])
