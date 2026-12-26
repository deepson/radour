# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for the proposed PCM fixture change. No Ardour install required."""
import unittest
import xml.etree.ElementTree as ET

from export_start_routes import missing_master_links, wire_pcm_master


def ports():
    root = ET.Element("Session")
    routes = ET.SubElement(root, "Routes")
    for route, direction, suffix in (("Anna", "Output", "audio_out"), ("Master", "Input", "audio_in")):
        io = ET.SubElement(ET.SubElement(routes, "Route", name=route), "IO", direction=direction)
        for channel in (1, 2):
            ET.SubElement(io, "Port", type="audio", direction=direction, name=f"{route}/{suffix} {channel}")
    return root


class MasterLinks(unittest.TestCase):
    def test_partial_snapshots(self):
        for mask in range(16):
            with self.subTest(mask=mask):
                xml = ports()
                for i, (port, target) in enumerate(missing_master_links(xml)):
                    if mask & (1 << i):
                        ET.SubElement(port, "Connection", other=target)
                self.assertEqual(wire_pcm_master(xml), 4 - bin(mask).count("1"))
                self.assertEqual([c.get("other") for c in xml.iter("Connection")],
                                 ["Master/audio_in 1", "Master/audio_in 2", "Anna/audio_out 1", "Anna/audio_out 2"])
                before = ET.tostring(xml)
                self.assertEqual(wire_pcm_master(xml), 0)
                self.assertEqual(ET.tostring(xml), before)

    def test_invalid_routing_is_not_overwritten(self):
        for fault in ("duplicate", "swapped", "external", "wrong-port"):
            with self.subTest(fault=fault):
                xml = ports()
                last = list(xml.iter("Port"))[-1]
                if fault == "duplicate":
                    for _ in range(2):
                        ET.SubElement(last, "Connection", other="Anna/audio_out 2")
                elif fault == "swapped":
                    ET.SubElement(last, "Connection", other="Anna/audio_out 1")
                elif fault == "external":
                    ET.SubElement(last, "ExtConnection", other="system:capture_1")
                else:
                    last.set("name", "unexpected")
                before = ET.tostring(xml)
                with self.assertRaises(ValueError):
                    wire_pcm_master(xml)
                self.assertEqual(ET.tostring(xml), before)


if __name__ == "__main__":
    unittest.main()
