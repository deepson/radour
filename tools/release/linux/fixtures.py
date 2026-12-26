# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate the private Base and Music templates using the newly installed CLI."""
from pathlib import Path
import shutil
import sys
import tempfile
import xml.etree.ElementTree as ET

lab = Path(__file__).resolve().parents[2] / "lab"
sys.path[:0] = [str(lab / "music"), str(lab)]
import test_pcm
import make as music


def create(studio_bin, kit):
    base = kit / "examples/Base"
    song = kit / "examples/Music"
    if base.exists() or song.exists():
        raise SystemExit("Expected a fresh staging directory")
    with tempfile.TemporaryDirectory() as work:
        source = test_pcm.seed_session(Path(work), studio_bin, test_pcm.reference_audio()["24"])
        tree = ET.fromstring(test_pcm.variant(source, "1", True).decode().replace("Anna", "Анна А"))
        # No autostart, punch or connection to a physical port on first open.
        tree.find('Config/Option[@name="auto-play"]').set("value", "0")
        for port in tree.findall("Routes/Route/IO/Port"):
            for conn in port.findall("Connection"):
                if ":" in conn.get("other", ""):
                    port.remove(conn)
        ET.ElementTree(tree).write(source / "Base.ardour", encoding="utf-8", xml_declaration=True)
        shutil.copytree(source, base, ignore=shutil.ignore_patterns("*.bak"))
    music.STUDIO_BIN = studio_bin
    music.seed(song, kit / "host")
    music.populate(song)


if __name__ == "__main__":
    create(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True))
