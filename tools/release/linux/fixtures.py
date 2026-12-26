# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate disposable Base and Music projects from synthetic inputs."""
import base64
from pathlib import Path
import shutil
import sys
import tempfile
import uuid
import xml.etree.ElementTree as ET

lab = Path(__file__).resolve().parents[2] / "lab"
sys.path[:0] = [str(lab / "music"), str(lab)]
import test_pcm
import make as music


def create_music(song, host):
    # Building 16 live connections with ardour9-lua while Dummy is processing
    # can crash the CLI. Use the reviewed empty routing from prepare.lua and
    # embed exactly the sample bank built into this installation of Octet.
    here = Path(__file__).resolve().parent
    tree = ET.parse(here / "Music.template.xml")
    root = tree.getroot()
    root.set("uuid", str(uuid.uuid4()))
    octet = root.find('Routes/Route[@name="Octet"]/Processor[@unique-id="urn:dawlab:octet"]')
    state = song / "plugins" / octet.attrib["id"] / octet.find("lv2").attrib["state-dir"]
    state.mkdir(parents=True)
    shutil.copyfile(here / "octet/manifest.ttl", state / "manifest.ttl")
    factory = (host / "lv2/octet.lv2/factory.oct").read_bytes()
    if not factory.startswith(b"OCT1"):
        raise ValueError("Invalid Octet factory bank")
    template = (here / "octet/state.ttl.in").read_text()
    bank = base64.encodebytes(factory).decode("ascii").rstrip()
    (state / "state.ttl").write_text(template.replace("@FACTORY@", bank))
    for subdir in ("audiofiles", "midifiles"):
        (song / "interchange" / song.name / subdir).mkdir(parents=True)
    tree.write(song / "Music.ardour", encoding="utf-8", xml_declaration=True)
    (song / "instant.xml").write_text('<instant><LastUsedSnapshot name="Music"/></instant>\n')
    music.populate(song)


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
    create_music(song, kit / "host")


if __name__ == "__main__":
    create(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True))
