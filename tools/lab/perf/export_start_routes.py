# SPDX-License-Identifier: GPL-3.0-or-later
"""Declare both ends of Anna -> Master in the synthetic PCM fixture only."""
import xml.etree.ElementTree as ET


def missing_master_links(xml):
    sides = (("Anna", "Output", "audio_out"), ("Master", "Input", "audio_in"))
    channels = []
    for route, direction, suffix in sides:
        ports = xml.findall(f'Routes/Route[@name="{route}"]/IO[@direction="{direction}"]/Port')
        names = [f"{route}/{suffix} {i}" for i in (1, 2)]
        if [p.get("name") for p in ports] != names or any(
                p.get("type") != "audio" or p.get("direction") != direction for p in ports):
            raise ValueError(f"Expected ordered stereo ports on {route} {direction}")
        channels.append(ports)

    missing = []
    for output, input_port in zip(*channels):
        for port, peer in ((output, input_port), (input_port, output)):
            actual = [c.get("other") for c in port.findall("Connection")]
            target = peer.get("name")
            if port.findall("ExtConnection[@other]") or (actual and actual != [target]):
                raise ValueError(f"Unexpected routing on {port.get('name')}: {actual}")
            if not actual:
                missing.append((port, target))
    return missing


def wire_pcm_master(xml):
    """Call during seed construction, before any render. Reject contradictory edges."""
    missing = missing_master_links(xml)
    for port, target in missing:
        ET.SubElement(port, "Connection", other=target)
    return len(missing)
