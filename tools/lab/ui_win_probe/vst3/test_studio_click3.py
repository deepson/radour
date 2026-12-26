#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Native controls for Studio VST3 evidence. No bwrap, Wine or DISPLAY."""
import base64
from pathlib import Path
import struct
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

sys.path.insert(0, str(Path(__file__).resolve().parent))
import studio_click3 as launch
import window3 as ui


def preset(value=.75):
    bits, = struct.unpack("<Q", struct.pack("<d", value))
    payload = struct.pack("<QQ", bits, bits ^ 0x314b43494c433356)
    return (struct.pack("<4sI32sQ", b"VST3", 1, ui.UID.encode(), 80) + payload * 2 +
            struct.pack("<4sI4sQQ4sQQ", b"List", 2, b"Comp", 48, 16, b"Cont", 64, 16))


class TestStudio3(unittest.TestCase):
    def test_namespace(self):
        cmd = launch.command(Path("/temporary"), Path("/box"))
        for flag in ("--unshare-all", "--clearenv", "--new-session", "--die-with-parent"):
            self.assertIn(flag, cmd)
        for forbidden in ("--bind", "--share-net", "/box/runtime", "/tmp/.X11-unix", "/dev/snd"):
            self.assertNotIn(forbidden, cmd)
        self.assertIn("-nolisten tcp", cmd[-1])
        self.assertIn("ardour-vst3-scanner", cmd[-1])
        external = launch.command(Path("/temporary"), Path("/box"), True)
        self.assertEqual(external[:-1], cmd[:-1])
        self.assertEqual(external[-1], cmd[-1] + " --external-resize")
        self.assertNotIn("ClickProbe.dll", str(cmd))
        mounts = [(cmd[i+1], cmd[i+2]) for i, word in enumerate(cmd) if word == "--ro-bind"]
        self.assertIn(("/temporary/runtime/yabridge/libyabridge-chainloader-vst3.so", ui.MODULE), mounts)
        self.assertEqual([to for _, to in mounts if "/backends/" in to],
                         ["/studio/lib/ardour9/backends/libdummy_audiobackend.so"])
        link = cmd.index("/probe/fixture/ClickProbe3.vst3")
        self.assertEqual(cmd[link-1], "--symlink")
        self.assertEqual(cmd[link+1], ui.BUNDLE + "/Contents/x86_64-win/ClickProbe3.vst3")

    def test_binary(self):
        data = preset()
        self.assertEqual(ui.decode(data), .75)
        for n in range(len(data)):
            corrupted = bytearray(data)
            corrupted[n] ^= 1
            with self.subTest(offset=n), self.assertRaises(RuntimeError):
                ui.decode(corrupted)
        for bad in (data[:-1], data + b"x", data[:64] + preset(1)[64:], preset(float("nan")), preset(-1)):
            with self.assertRaises(RuntimeError):
                ui.decode(bad)

    def test_state(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            cache = folder / "test.v3i"
            data = (f'<VST3Cache module="{ui.MODULE}" bundle="{ui.BUNDLE}">'
                    f'<VST3Info uid="{ui.UID}" name="Lab Click Probe 3"/></VST3Cache>')
            cache.write_text(data)
            ui.check_cache(folder)
            cache.write_text(data.replace(ui.UID, "other"))
            with self.assertRaises(RuntimeError):
                ui.check_cache(folder)
            session = folder / "Test.ardour"
            xml = f"""<Session><Routes><Route id="14" name="Windows">
<Processor id="42" type="vst3" active="1" unique-id="{ui.UID}"><vst3>
<Port id="101" value="1"/><chunk>{base64.b64encode(preset(1)).decode()}</chunk></vst3>
</Processor></Route></Routes></Session>"""
            session.write_text(xml)
            self.assertEqual(ui.state(session, True), ("P-14-42", 1))
            self.assertEqual(ET.parse(session).find("./Extra/UI/Window").get("custom-ui"), "1")
            for old, new in (('value="1"', 'value=".75"'), ('active="1"', 'active="0"'),
                             ('id="101"', 'id="0"'), (ui.UID, "other")):
                session.write_text(xml.replace(old, new))
                with self.assertRaises(RuntimeError):
                    ui.state(session)

    def test_evidence(self):
        log = ["LUA ClickProbe3 create 42 1"]
        for phase, bar in (("first", 272), ("reopen", 204)):
            log.extend([f"GTK START {phase} P-14-42",
                        "'/probe/fixture/ClickProbe3.vst3' 'individually, 64-bit' 5.1.1-72-g7529c2d6",
                        "'/studio/runtime/yabridge/libyabridge-vst3.so'",
                        "'/studio/runtime/yabridge/yabridge-host.exe'",
                        f"GTK READY {phase} bar={bar} width=360 window=1,2 editor=3,4"])
            if phase == "first":
                for pos, width, pt, pixels in [(1, 360, "74,64", 68)] * 2 + [
                        (2, 360, "286,64", 136), (2, 540, "429,228", 408),
                        (3, 540, "111,228", 306), (3, 360, "74,152", 204)]:
                    log.append(f"CLICK window={pos},2 editor=3,4 width={width} sent={pt} "
                               f"received={pt} delta=0,0 bar={pixels}")
                log.extend(["RESIZE method=button from=360 to=540 bar=204",
                            "RESIZE method=button from=540 to=360 bar=204",
                            "PASS private VST3 movement, button, exact clicks and gain"])
            log.extend([f"GTK STATE {phase} P-14-42 Port=0.75 Comp=0.75 Cont=0.75", f"GTK DONE {phase}"])
        text = "\n".join(log + ["LUA ClickProbe3 verify 42 0.75", "PASS Studio ClickProbe3"])
        launch.validate(text)
        external = text.replace("button", "XResizeWindow").replace(
            "RESIZE method=", "XResizeWindow GTK=360x250\nRESIZE method=")
        launch.validate(external, external_resize=True)
        with self.assertRaises(ValueError):
            launch.validate(external)
        with self.assertRaises(ValueError):
            launch.validate(text, external_resize=True)
        wider = text.replace("360", "383").replace("to=540 bar=204", "to=540 bar=transient")
        for a, b in ((272, 290), (68, 73), (136, 145), (204, 218)):
            wider = wider.replace(f"bar={a}", f"bar={b}")
        wider = wider.replace("bar=transient", "bar=204")
        launch.validate(wider)
        with self.assertRaises(ValueError):
            launch.validate(wider.replace("bar=73", "bar=72"))
        for old, new in (("received=429,", "received=430,"), ("window=2,", "window=1,"),
                         ("Cont=0.75", "Cont=1.0"), ("verify 42", "verify 43"),
                         ("ClickProbe3.vst3", "Other.vst3"), ("bar=204", "bar=68")):
            with self.subTest(field=old), self.assertRaises(ValueError):
                launch.validate(text.replace(old, new, 1))


if __name__ == "__main__":
    unittest.main(verbosity=2)
