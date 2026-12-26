#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build-time helper. Rasterize the same in-tree Ardour icons as GTK.
Run after a native Linux Waf build. No GTK or Cairo in the GPUI process.
The packed asset is checked in so Rust-only builds can run offline.
"""
import ctypes as c
import os
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[3]
LIBS = ROOT / "build/libs"
DEST = ROOT / "rust-daw/crates/desktop/src/ardour/live/view/icons.bgra"
SIZE = 40
NAMES = """ToolGrab ToolRange ToolCut ToolDraw ToolContent
TransportStart TransportPlay TransportStop RecButton
ZoomIn ZoomOut ZoomFull
TimeAxisShrink TimeAxisExpand EditorFollowPlayhead
StripWidth HideEye AttachmentLeft AttachmentRight AttachmentBottom ToolStretch
TransportPanic TransportMetronom TransportEnd TransportLoop TransportRange TransportAutoReturn
""".split()


def render():
    if sys.byteorder != "little":
        raise RuntimeError("BGRA assets require a little-endian build machine")
    header = (ROOT / "libs/widgets/widgets/ardour_icon.h").read_text()
    values = header.split("enum Icon {", 1)[1].split("};", 1)[0].split(",")
    values = [re.sub(r"//.*", "", s).strip() for s in values]
    # Itanium C++ ABI for ArdourWidgets::ArdourIcon::render in the Linux build
    widgets = c.CDLL(str(LIBS / "widgets/libwidgets.so"))
    draw = getattr(widgets, "_ZN13ArdourWidgets10ArdourIcon6renderEP6_cairoNS0_4IconEiiN9Gtkmm2ext11ActiveStateEj")
    ptr, i = c.c_void_p, c.c_int
    draw.argtypes = [ptr, i, i, i, i, c.c_uint32]
    draw.restype = c.c_bool
    cairo = c.CDLL("libcairo.so.2")
    for name, result, args in [
        ("image_surface_create_for_data", ptr, [ptr, i, i, i, i]),
        ("create", ptr, [ptr]), ("destroy", None, [ptr]),
        ("surface_flush", None, [ptr]), ("surface_destroy", None, [ptr]),
    ]:
        fn = getattr(cairo, "cairo_" + name)
        fn.restype = result
        fn.argtypes = args
    packed = bytearray()
    for name in NAMES:
        data = c.create_string_buffer(4 * SIZE * SIZE)
        surface = cairo.cairo_image_surface_create_for_data(data, 0, SIZE, SIZE, SIZE*4)
        context = cairo.cairo_create(surface)
        try:
            if not draw(context, values.index(name), SIZE, SIZE, 0, 0xeeeeeeff):
                raise ValueError(name)
            cairo.cairo_surface_flush(surface)
            if not any(data.raw):
                raise ValueError(name)
            packed.extend(data.raw)
        finally:
            cairo.cairo_destroy(context)
            cairo.cairo_surface_destroy(surface)
    DEST.write_bytes(packed)


if __name__ == "__main__":
    if "--native" not in sys.argv:
        dirs = sorted({str(p.parent) for p in LIBS.rglob("*.so*")})
        os.execve(sys.executable, [sys.executable, __file__, "--native"],
                  {**os.environ, "LD_LIBRARY_PATH": os.pathsep.join(dirs)})
    render()
