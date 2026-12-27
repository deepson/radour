# SPDX-License-Identifier: GPL-3.0-or-later
"""Run libsamplerate SRC_SINC_BEST_QUALITY on synthetic mono Float32."""
import ctypes as c
import sys


class Data(c.Structure):
    _fields_ = [
        ("data_in", c.POINTER(c.c_float)),
        ("data_out", c.POINTER(c.c_float)),
        ("input_frames", c.c_long),
        ("output_frames", c.c_long),
        ("input_frames_used", c.c_long),
        ("output_frames_gen", c.c_long),
        ("end_of_input", c.c_int),
        ("src_ratio", c.c_double),
    ]


def main():
    src, dst = map(int, sys.argv[1:])
    if not (8000 <= src <= 384000 and 8000 <= dst <= 384000):
        raise ValueError("rate")
    raw = sys.stdin.buffer.read(65536 * 4 + 1)
    if not raw or len(raw) % 4:
        raise ValueError("mono input")
    frames = len(raw) // 4
    samples = (c.c_float * frames).from_buffer_copy(raw)
    size = frames * dst // src + 16
    output = (c.c_float * size)()
    data = Data(samples, output, frames, size, 0, 0, 1, dst / src)
    native = c.CDLL("libsamplerate.so.0")
    native.src_simple.argtypes = [c.POINTER(Data), c.c_int, c.c_int]
    native.src_simple.restype = c.c_int
    if native.src_simple(c.byref(data), 0, 1) != 0:
        raise RuntimeError("src_simple")
    if data.input_frames_used != frames or not 0 < data.output_frames_gen < size:
        raise RuntimeError("incomplete conversion")
    sys.stdout.buffer.write(bytes(output)[:data.output_frames_gen * 4])


if __name__ == "__main__":
    main()
