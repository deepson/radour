#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a relocatable Calf GTK2 interface from the local pinned source. No DSP."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess as sp
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ARCHIVE = "2d304eed88e87438b2b8857a2f4480046bf4003bce2e17a042abdbbf7d59122f"


def build(archive, dest):
    if hashlib.sha256(archive.read_bytes()).hexdigest() != ARCHIVE:
        raise ValueError("Expected the pinned Calf 0.90.9 source from the bundle")
    with tempfile.TemporaryDirectory(prefix="dawlab-calf-build-") as folder:
        tmp = Path(folder)
        env = dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=folder, TMPDIR=folder)
        with tarfile.open(archive, "r:gz") as source:
            source.extractall(tmp, filter="data")
        src = tmp / "calf-0.90.9"
        shutil.copyfile(HERE.parent / "ui_peer/calf/CMakeLists.txt", src / "CMakeLists.txt")
        # No direct DSP instance, access handles or Atom configuration in this client.
        cpp = src / "src/lv2gui.cpp"
        text = cpp.read_text().replace("uint32_t property_type, string_type, event_transfer;",
                                      "uint32_t property_type = 0, string_type = 0, event_transfer = 0;")
        cpp.write_text("".join(line for line in text.splitlines(True) if "CALF DEBUG:" not in line))
        out = tmp / "build"
        for cmd in (["cmake", "-S", src, "-B", out, "-G", "Ninja"],
                    ["cmake", "--build", out, "--parallel", "1", "--target", "calflv2gui"]):
            sp.run(cmd, check=True, env=env, cwd=tmp, timeout=300)
        dest.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(out / "libcalflv2gui.so", dest / "dawlab-calf-ui.so")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("host", type=Path)
    args = parser.parse_args()
    build(args.archive, args.host)
