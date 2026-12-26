# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify the offline Music seed without a running DAW or installed plugins."""
import base64
from pathlib import Path
import tempfile
import unittest
import xml.etree.ElementTree as ET

from fixtures import create_music
from kit import PADS, bank


class MusicTemplate(unittest.TestCase):
    def test_routing_and_embedded_bank(self):
        with tempfile.TemporaryDirectory() as work:
            host = Path(work) / "host"
            factory = host / "lv2/octet.lv2/factory.oct"
            factory.parent.mkdir(parents=True)
            factory.write_bytes(bank())
            song = Path(work) / "Music"
            create_music(song, host)
            root = ET.parse(song / "Music.ardour")
            octet = root.find('Routes/Route[@name="Octet"]')
            self.assertFalse(root.findall(".//ExtConnection"))
            outputs = octet.findall('IO/Port[@direction="Output"][@type="audio"]')
            self.assertEqual(len(outputs), len(PADS) * 2)
            for i, port in enumerate(outputs):
                bus = PADS[i // 2]
                target = f"{bus}/audio_in {i % 2 + 1}"
                self.assertEqual([c.attrib["other"] for c in port.findall("Connection")], [target])
                reverse = root.find(f'Routes/Route[@name="{bus}"]/IO/Port[@name="{target}"]/Connection')
                self.assertEqual(reverse.attrib["other"], port.attrib["name"])
            sources = root.findall('Sources/Source[@type="midi"]')
            self.assertEqual(len(sources), 6)
            for source in sources:
                midi = song / "interchange/Music/midifiles" / source.attrib["name"]
                self.assertTrue(midi.read_bytes().startswith(b"MThd"))
            state, = song.glob("plugins/*/state1/state.ttl")
            encoded = state.read_text().split('"""')[1]
            self.assertEqual(base64.b64decode(encoded), factory.read_bytes())


if __name__ == "__main__":
    unittest.main()
