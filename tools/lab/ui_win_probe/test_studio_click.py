#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic XML, log and mount checks only. No X11 or Windows host."""
import base64
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

sys.path.insert(0, str(Path(__file__).resolve().parent))
import studio_click as launch
import studio_window as ui


class TestStudio(unittest.TestCase):
    def test_reopened_stderr(self):
        # A bridge opening its own descriptor for append must not let the
        # parent's next stdout line overwrite the plugin path.
        cmd = [sys.executable, "-IB", "-c", """
import os
os.write(1, b'GTK START first\\n')
fd = os.open('/dev/stderr', os.O_WRONLY | os.O_APPEND)
os.write(fd, b'ClickProbe.dll\\n')
os.close(fd)
os.write(1, b'GTK DONE first\\n')
"""]
        with tempfile.TemporaryDirectory() as work:
            dest = Path(work) / "probe.log"
            code, text = launch.capture(cmd, work, {}, dest)
            self.assertEqual(code, 0)
            self.assertEqual(text, "GTK START first\nClickProbe.dll\nGTK DONE first\n")
            self.assertEqual(dest.read_text(), text)
            with self.assertRaises(FileExistsError):
                launch.capture(cmd, work, {}, dest)

    def test_state(self):
        def fixture(path, gain, corrupt=0, uid=ui.UID):
            bits, = struct.unpack("<I", struct.pack("<f", gain))
            data = struct.pack("<III", 0x31434c44, bits, bits ^ 0xffffffff ^ corrupt)
            path.write_text(f"""<Session><Routes><Route name="Windows" id="14">
<Processor id="42" unique-id="{uid}"><lxvst><chunk>{base64.b64encode(data).decode()}</chunk></lxvst>
</Processor></Route></Routes></Session>""")

        with tempfile.TemporaryDirectory() as work:
            session = Path(work) / "Test.ardour"
            fixture(session, 1)
            self.assertEqual(ui.state(session, True), ("P-14-42", 1))
            self.assertEqual(ET.parse(session).find("./Extra/UI/Window").get("custom-ui"), "1")
            with self.assertRaises(RuntimeError):
                ui.state(session, True)
            fixture(session, .75)
            self.assertEqual(ui.state(session), ("P-14-42", .75))
            fixture(session, .5, corrupt=1)
            with self.assertRaises(RuntimeError):
                ui.state(session)
            fixture(session, .5, uid="123")
            with self.assertRaises(RuntimeError):
                ui.state(session)

    def test_namespace(self):
        cmd = launch.command(Path("/temporary"), Path("/box"))
        for flag in ("--unshare-all", "--clearenv", "--new-session", "--die-with-parent"):
            self.assertIn(flag, cmd)
        self.assertNotIn("--bind", cmd)
        self.assertIn("-nolisten tcp", cmd[-1])
        mounts = [(cmd[i+1], cmd[i+2]) for i, word in enumerate(cmd) if word == "--ro-bind"]
        self.assertIn(("/temporary/runtime", "/studio/runtime"), mounts)
        self.assertEqual([to for _, to in mounts if to.endswith(".dll")], ["/probe/fixture/ClickProbe.dll"])
        self.assertEqual([to for _, to in mounts if "/backends/" in to],
                         ["/studio/lib/ardour9/backends/libdummy_audiobackend.so"])
        self.assertNotIn("/box/runtime", cmd)
        self.assertNotIn("/tmp/.X11-unix", cmd)
        self.assertNotIn("LAB_RT_SNAPSHOT", cmd)
        rt_cmd = launch.command(Path("/temporary"), Path("/box"), rt_snapshot=True)
        index = rt_cmd.index("LAB_RT_SNAPSHOT")
        self.assertEqual(rt_cmd[index-1:index+2], ["--setenv", "LAB_RT_SNAPSHOT", "1"])
        self.assertEqual(rt_cmd[:index-1] + rt_cmd[index+2:], cmd)

    def test_descendants(self):
        with tempfile.TemporaryDirectory() as work:
            proc = Path(work)
            host = "1000-2000 r-xp 0 00:01 1 /studio/runtime/yabridge/yabridge-host.exe.so\n"
            dll = "3000-4000 r-xp 0 00:01 2 /probe/fixture/ClickProbe.dll\n"
            for pid, children, maps in ((1, "2 4", host), (2, "3", ""), (3, "", host + dll),
                                        (4, "", host.replace("r-xp", "r--p")), (5, "", host)):
                folder = proc / str(pid)
                task = folder / "task" / str(10 + pid)
                task.mkdir(parents=True)
                (task / "children").write_text(children)
                (folder / "maps").write_text(maps)
            self.assertEqual(ui.descendants(1, proc), [(3, True)])
            (proc / "3/maps").write_text(host)
            self.assertEqual(ui.descendants(1, proc), [(3, False)])
            (proc / "3/maps").write_text(host.replace("/studio/", "/elsewhere/"))
            self.assertEqual(ui.descendants(1, proc), [])

    def test_rt_report(self):
        idle = dict(count=0, priority_min=None, priority_max=None)
        counts = dict(processes=1, OTHER=dict(count=4, priority_min=0, priority_max=0),
                      RR=idle, FIFO=idle, other_policies=0)
        snap = dict(scope="self_and_confirmed_descendants", incomplete=False, limited=False,
                    studio=counts, yabridge=counts.copy())
        data = dict(schema_version=1, scope="linux_control_thread", thread_snapshot=snap,
                    audio=dict(sample_rate_hz=48000, block_size_frames=1024, period_us=21333.333333))

        def capture():
            return ("GTK SAVED first P-14-42 0.5\nRT HOSTS before=1 after=1 stable=1 dll_maps=1\n"
                    "RT JSON " + json.dumps(data) + "\nGTK DONE first\n")

        with tempfile.TemporaryDirectory() as work:
            target = Path(work) / "rt.json"
            log = capture()
            launch.inspect_rt(log, target)
            self.assertEqual(json.loads(target.read_text()), data)
            with self.assertRaises(FileExistsError):
                launch.inspect_rt(log, target)
            snap.update(incomplete=True, limited=True)
            launch.inspect_rt(capture(), target.with_name("partial.json"))
            snap["yabridge"]["processes"] = 0
            missing = capture()
            for i, bad in enumerate((missing, log + log, log.replace("stable=1", "stable=0"),
                                     log.replace("GTK SAVED first", "GTK SAVED reopen"),
                                     log.replace("21333.333333", "21333"),
                                     log.replace('"priority_max": 0', '"priority_max": -1'))):
                with self.subTest(i=i), self.assertRaises(ValueError):
                    launch.inspect_rt(bad, target.with_name(f"{i}.json"))
            # Keep raw evidence when detection fails.
            self.assertEqual(json.loads(target.with_name("0.json").read_text()), data)

    def test_evidence(self):
        log = "LUA LCk1 create 42 1\n"
        for phase, gain in (("first", .5), ("reopen", .75)):
            before, after = (213, 684) if phase == "first" else (684, 143)
            point, bar = ("286,64", 136) if phase == "first" else ("74,152", 204)
            log += f"""GTK START {phase} P-14-42
'/probe/fixture/ClickProbe.dll'
'individually, 64-bit'
'/studio/runtime/yabridge/libyabridge-vst2.so'
'/studio/runtime/yabridge/yabridge-host.exe'
5.1.1-72-g7529c2d6
"""
            log += f"CLICK window={before},147 editor={before},181 sent=74,64 received=74,64 pixels=25 bar=68\n" * 2
            log += f"CLICK window={after},147 editor={after},181 sent={point} received={point} pixels=25 bar={bar}\n"
            log += f"GTK SAVED {phase} P-14-42 {gain}\nGTK DONE {phase}\n"
        log += "LUA LCk1 verify 42 0.75\nPASS Studio LCk1 test\n"
        launch.validate(log, True)
        for marker in ("verify 42", "5.1.1-72-g7529c2d6", "ClickProbe.dll", "CLICK window=", "GTK SAVED reopen"):
            with self.assertRaises(ValueError):
                launch.validate(log.replace(marker, "wrong", 1), True)
        for marker, wrong in (("received=74,64", "received=75,64"), ("window=684,147", "window=685,147")):
            with self.assertRaises(ValueError):
                launch.validate(log.replace(marker, wrong, 1), True)
        with self.assertRaises(ValueError):
            launch.validate(log.replace("'/probe/fixture/ClickProbe.dll'", "", 1) +
                            "'/probe/fixture/ClickProbe.dll'\n", True)


if __name__ == "__main__":
    unittest.main()
