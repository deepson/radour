#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build standalone project wizard assets once, from a staged DAW Lab installation."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import generate as gen

START = """#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
script="$(readlink -f -- "${BASH_SOURCE[0]}")"
root="${script%/bin/dawlab-new-project}"
exec python3 -IB "$root/share/dawlab/new-project/new_project.py" "$@"
"""


def empty(box, work):
    root, args = gen.sandbox(box, None, "blank")
    args += ["--bind", work, "/work", "--chdir", "/work", "--",
             root + "/bin/dawlab9-new_session", "-s", "48000", "-m", "2", "/work/Empty"]
    subprocess.run(args, stdin=subprocess.DEVNULL, env={"PATH": "/usr/bin:/bin"}, timeout=60, check=True)
    seed = ET.parse(work / "Empty/Empty.ardour").getroot()
    routes = seed.findall("Routes/Route")
    gen.require([r.get("name") for r in routes] == ["Master"], "Expected an empty session with Master")
    outputs = routes[0].findall("IO[@direction='Output']/Port")
    gen.require(len(outputs) == 2, "Expected stereo Master")
    for port in outputs:
        # A marker without "other" records a deliberate disconnection.
        # Dropping it would make PortManager auto-connect Master on reopen.
        for ext in port.findall("ExtConnection[@other]"):
            port.remove(ext)
        gen.require(port.find("ExtConnection[@for='JACK']") is not None, "Missing disconnected Master state")
    gen.require(not seed.findall(".//Connection"), "Unexpected connections on Master")
    return seed


def prepare(box, out):
    box = box.resolve(strict=True)
    gen.require(not os.path.lexists(out) and not out.resolve().is_relative_to(box),
                "Use a new directory outside the package")
    with tempfile.TemporaryDirectory(prefix="dub-seeds-") as directory:
        work = Path(directory)
        voices = ET.parse(gen.generate(box, work / "seeds")).getroot()
        blank = empty(box, work)
        for seed in (voices, blank):
            seed.attrib.pop("name")
            seed.attrib.pop("uuid")
            gen.require(seed.get("sample-rate") == "48000" and not seed.findall(".//ExtConnection[@other]")
                        and not seed.findall("Sources/Source") and not seed.findall(".//Region")
                        and not seed.findall("Extra/DAWLabSubtitles"), "Unexpected template content")
            for node in seed.iter():
                for text in [*node.attrib.values(), (node.text or "").strip()]:
                    gen.require(not text.startswith(("/", "file:")) and
                                all(s not in text for s in ("/home/", "/tmp/", "/work/", "/opt/")),
                                f"Unexpected path in {node.tag}")
        out.mkdir(mode=0o700)
        try:
            dest = out / "share/dawlab/new-project"
            dest.mkdir(parents=True)
            for name in ("new_project.py", "generate.py", "cue_reader.py", "README.md"):
                shutil.copyfile(HERE / name, dest / name)
            for seed, name in ((voices, "two-voices.xml"), (blank, "empty.xml")):
                ET.ElementTree(seed).write(dest / name, encoding="utf-8", xml_declaration=True)
            launcher = out / "bin/dawlab-new-project"
            launcher.parent.mkdir()
            launcher.write_text(START, encoding="utf-8")
            launcher.chmod(0o755)
        except BaseException:
            shutil.rmtree(out)
            raise
    print(f"Prepared {launcher}")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--box", required=True, type=Path)
    cli.add_argument("--out", required=True, type=Path)
    prepare(**vars(cli.parse_args()))
