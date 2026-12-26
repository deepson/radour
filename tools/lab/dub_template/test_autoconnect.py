#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Repeat the reported two-role CLI invocation in ten fresh sessions, without retries."""
import argparse
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
generator = runpy.run_path(str(HERE / "generate.py"))
require = generator["require"]


def reject_late_capture(data):
    # Reproduce the stale binding observed in the old generator's Dummy XML.
    xml = ET.fromstring(data)
    port = xml.find("Routes/Route[@name='Ян']/IO[@direction='Input']/Port")
    ET.SubElement(port, "ExtConnection", {"for": "JACK", "other": "system:capture_2"})
    try:
        generator["verify_xml"](ET.tostring(xml, encoding="utf-8"))
    except RuntimeError as error:
        require("Ян/audio_in 1" in str(error) and "system:capture_2" in str(error), str(error))
        return
    raise RuntimeError("accepted late AutoConnect capture")


def exercise(box, root):
    for i in range(1, 11):
        out = root / f"Две роли {i}"
        subprocess.run([sys.executable, "-IB", HERE / "generate.py", "--box", box, "--out", out,
                        "--subtitles", HERE / "two_roles.ass", "--roles", "Ника", "Ян",
                        "--lead-ms", "1750", "--modes", "region", "placeholder"],
                       check=True, timeout=240, stdin=subprocess.DEVNULL)
        data = (out / "DubLab/DubLab.ardour").read_bytes()
        generator["verify_xml"](data)
        xml = ET.fromstring(data)
        require(not xml.findall(".//ExtConnection[@other]"), f"external connection on run {i}")
        node = xml.find("Extra/DAWLabSubtitles")
        require(node is not None and node.get("lead-ms") == "1750", "missing subtitles or wrong lead")
        actors = [xml.find(f"Routes/Route[@name='{name}']").attrib["id"] for name in ("Ника", "Ян")]
        tracks = [(t.get("id"), t.get("visible"), t.get("lane")) for t in node.findall("Track")]
        require(tracks == [(actors[0], "1", "0"), (actors[1], "1", "1")], "wrong role bindings")
        if i == 1:
            reject_late_capture(data)
    print("PASS: 10/10 independent sessions, no external ports, late capture rejected")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dub-ports-", dir="/tmp") as tmp:
        exercise(args.box.resolve(strict=True), Path(tmp))
