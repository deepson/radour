#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic PCM, log and isolation tests. No subprocess, DAW or Wine is launched."""
import argparse
import importlib.util
import io
import os
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import MagicMock, patch
import wave
from xml.etree import ElementTree as ET

spec = importlib.util.spec_from_file_location("audio", Path(__file__).with_name("session_audio.py"))
audio = importlib.util.module_from_spec(spec)
spec.loader.exec_module(audio)
spec = importlib.util.spec_from_file_location("driver", Path(__file__).with_name("session_audio_driver.py"))
driver = importlib.util.module_from_spec(spec)
spec.loader.exec_module(driver)
WORK = None


def packet(data):
    fmt = struct.pack("<HHIIHH", 3, 2, 48000, 384000, 8, 32)
    raw = b"WAVEfmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(data)) + data
    raw = b"RIFF" + struct.pack("<I", len(raw)) + raw
    return struct.pack("<I", len(raw)) + raw


def trace(bridge):
    dll = "/profile/wine/drive_c/Program Files/VstPlugins/Gain.dll"
    lines = ["DAWLAB_PROFILE_OK"] if bridge else []
    for phase in ("seed", "create", "reopen", "bypass", *audio.CASES[1:]):
        lines.append("AUDIO_BEGIN|" + phase)
        if phase != "seed" and bridge:
            source = "13:25:53 [Gain-" + phase + "] "
            for key, value in [("library", "/studio/runtime/yabridge/libyabridge-vst2.so"),
                               ("host", "/studio/runtime/yabridge/yabridge-host.exe"), ("plugin", dll),
                               ("wine prefix", "/profile/wine <overridden>"),
                               ("hosting mode", "individually, 64-bit")]:
                lines.append(source + key + ":   '" + value + "'")
            lines.append(source + "[Wine STDERR] Finished initializing '" + dll + "'")
        if phase in audio.CASES[1:]:
            lines.append("* Done.")
        else:
            if phase != "seed":
                lines.append(f"DAWLAB_LATENCY|{phase}|0")
                lines.append(f"DAWLAB_INSERT|{phase}|190|1279750193|0.375")
            lines.append("DAWLAB_DONE|" + phase)
        if phase != "seed":
            lines.append(f"AUDIO_MAP|{phase}|/probe/native/Gain.so")
        lines.append("AUDIO_END|" + phase)
    return "\n".join(lines) + "\n"


def paired_trace(group):
    wrapper = "/profile/test/home/.vst/yabridge/Gain.so"
    lines = []
    for line in trace(group != "native").splitlines():
        if line.startswith("AUDIO_BEGIN|"):
            phase = line.split("|")[1]
        if line.startswith("DAWLAB_LATENCY"):
            continue
        if line.startswith("DAWLAB_INSERT"):
            phase = line.split("|")[1]
            lines += [f"DUO_INSERT|{phase}|Anna|123|1279750193|0.25|0.75",
                      f"DUO_INSERT|{phase}|Boris|456|1279750193|0.5|0.125"]
            pids = {"native": "", "isolated": "2,3", "shared": "2"}[group]
            lines.append(f"DUO_HOSTS|{phase}|" + pids)
        elif line.startswith("13:25:53"):
            line = line.replace("individually, 64-bit", audio.runner.HOSTING[group])
            if group == "shared" and "Finished initializing" in line:
                if phase != "create":
                    continue  # the original owner of the Wine log stream has exited
                lines.append("[lab-gain-probe] Group host is up and running")
            if "hosting mode:" in line:
                prefix = line.partition("hosting mode:")[0]
                line += "\n" + prefix + "plugin type: 'VST2'"
                line += "\n" + prefix + """config from: '/profile/test/home/.vst/yabridge/yabridge.toml, section "Gain.so"'"""
            lines += [line, line.replace("[Gain-", "[Gain-second-")]
        elif line.startswith("AUDIO_MAP") and group != "native":
            if group == "shared":
                lines.append(f"DUO_SHARED|{phase}|2|56789")
            lines.append(line.replace("/probe/native/Gain.so", wrapper))
        elif line == "* Done.":
            lines += ["* Writing /profile/test/file.wav", line]
        else:
            lines.append(line)
    return "\n".join(lines) + "\n"


class Audio(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(dir=WORK)
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name)
        cls.wav = cls.root / "input.wav"
        cls.ref = audio.stimulus(cls.wav)

    def verify(self, name, changes, extra=b""):
        dest = self.root / name
        dest.mkdir()
        stream = b"".join(packet(changes.get(key, self.ref[key])) for key in audio.CASES)
        return audio.check_stream(stream + extra, dest, self.ref)

    def test_integer_oracle(self):
        with wave.open(str(self.wav), "rb") as f:
            self.assertEqual(f.getparams()[:4], (2, 3, 48000, 96037))
            raw = f.readframes(audio.FRAMES)
        dry = [int.from_bytes(raw[i:i + 3], "little", signed=True) / 8388608 for i in range(0, len(raw), 3)]
        self.assertEqual((dry[0], dry[35]), (0.25, -0.125))
        self.assertFalse(any(dry[1:35]) or any(dry[72000:120000]))
        self.assertTrue(dry[-2] and dry[-1])
        self.assertEqual(self.ref["bypass-pcm"], struct.pack(f"<{len(dry)}f", *dry))
        self.assertEqual(self.ref["live"], struct.pack(f"<{len(dry)}f", *(x * 0.375 for x in dry)))
        self.assertEqual(self.verify("good", {}), self.ref)

    def test_wrong_pcm(self):
        wet, dry, zero = self.ref["live"], self.ref["bypass-pcm"], self.ref["empty"]
        wrong = {"live": zero, "restored": bytes(8) + wet[:-8], "repeat": wet[:-1] + bytes([wet[-1] ^ 1]),
                 "bypass-pcm": wet, "empty": zero[:-4] + dry[-4:]}
        for case, data in wrong.items():
            with self.subTest(case=case), self.assertRaisesRegex(ValueError, "PCM mismatch"):
                self.verify(case, {case: data})
        with self.assertRaises(ValueError):
            self.verify("tail", {}, b"extra")
        with self.assertRaises(ValueError):
            self.verify("short", {"live": wet[:-8]})

    def test_real_host_evidence_required_for_every_export(self):
        for bridge, name in [(True, "yabridge"), (False, "native")]:
            log = trace(bridge)
            self.assertEqual(audio.check_log(log, name), "190")
            for marker in ("AUDIO_END|repeat", "* Done.", "bypass|190", "0.375", "DAWLAB_DONE|create",
                           "DAWLAB_LATENCY|reopen|0", "AUDIO_MAP|empty"):
                with self.subTest(marker=marker), self.assertRaises(ValueError):
                    audio.check_log(log.replace(marker, "omitted", 1), name)
        for marker in ("Finished initializing", "yabridge-host.exe", "wine prefix:", "drive_c", "0.375"):
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                audio.check_log(trace(True).replace(marker, "unknown"), "yabridge")
        with self.assertRaises(ValueError):
            audio.check_log(trace(True), "native")

    def test_mount_plans(self):
        box = self.root / "Studio"
        for host in ("yabridge", "native"):
            cmd = audio.sandbox(self.root, box, host)
            self.assertTrue({"--unshare-all", "--clearenv", "--cap-drop", "--die-with-parent"} <= set(cmd))
            self.assertFalse({"--bind", "--share-net", "/home"} & set(cmd))
            if host == "native":
                self.assertNotIn("/xvfb", cmd)
                self.assertNotIn("WINEPREFIX", cmd)
                self.assertIn("/probe/native/Gain.so", cmd)
                self.assertNotIn(str(box), cmd)
            else:
                self.assertIn("-nolisten tcp", cmd[-1])
                self.assertIn("DAWLAB_PROFILE_OK", cmd[-1])
                self.assertNotIn("/probe/native/Gain.so", cmd)
        with self.assertRaises(ValueError):
            audio.sandbox(self.root, box, "unknown")

    def test_profile_overlay_and_legacy_path(self):
        overlay = "/profile/test/home/.vst/yabridge"
        fixture = b'{"scan":{"vst2":"/profile/test/home/.vst/yabridge"}}'
        with patch.object(Path, "read_bytes", return_value=fixture):
            for env in ({"LXVST_PATH": overlay}, {"LXVST_PATH": "/empty", "DAWLAB_WINDOWS_VST2": overlay}):
                self.assertEqual(driver.plugin_path("yabridge", env), overlay + "/Gain.so")
            with self.assertRaises(AssertionError):
                driver.plugin_path("yabridge", {"LXVST_PATH": overlay, "DAWLAB_WINDOWS_VST2": "/wrong"})

    def test_multi_audio_and_master_connections(self):
        test = self.root / "multi"
        test.mkdir()
        source = test / "Signal.wav"
        result = audio.stimulus(source, multi=True)
        self.assertEqual(source.read_bytes(), self.wav.read_bytes())
        xml = ET.fromstring("<Session><Routes/><Playlists/></Session>")
        for i, name in enumerate(("Master", "Anna", "Boris")):
            route = ET.SubElement(xml.find("Routes"), "Route", name=name, id=str(i))
            if i:
                route.set("audio-playlist", str(10 + i))
                ET.SubElement(xml.find("Playlists"), "Playlist", id=str(10 + i)).set("orig-track-id", str(i))
            io = ET.SubElement(route, "IO", direction="Output" if i else "Input")
            for ch in (1, 2):
                ET.SubElement(io, "Port", type="audio", name=f"{name}/audio_{'out' if i else 'in'} {ch}")
        pairs = driver.dual_inputs(xml, source)
        channels = []
        for playlist, path in pairs:
            with wave.open(str(path), "rb") as f:
                raw = f.readframes(audio.FRAMES)
                channels.append([int.from_bytes(raw[i:i + 3], "little", signed=True)
                                 for i in range(0, len(raw), 3)])
        self.assertFalse(any(channels[0][1::2]) or any(channels[1][::2]))
        for port in xml.findall("Routes/Route[@name='Master']/IO/Port"):
            self.assertEqual(len(port.findall("Connection")), 2)
        expected = []
        for sample, (left, right) in enumerate(zip(*channels)):
            factors = (0.25, 0.5) if sample < 96000 else (0.75, 0.125)
            expected.append((left * factors[0] + right * factors[1]) / 8388608)
        self.assertEqual(result["live"], struct.pack(f"<{len(expected)}f", *expected))
        self.assertEqual(result["bypass-pcm"], self.ref["bypass-pcm"])
        self.assertNotEqual(result["live"], self.ref["live"])
        ET.SubElement(port, "Connection", other="foreign")
        with self.assertRaises(AssertionError):
            driver.dual_inputs(xml, source)

    def test_count_only_distinct_host_processes(self):
        proc = self.root / "proc"
        proc.mkdir()
        for name, image in (("4", driver.HOST_IMAGE), ("9", driver.HOST_IMAGE), ("self", driver.HOST_IMAGE),
                            ("8", b" /probe/Gain.dll"), ("11", driver.HOST_IMAGE + b".bak")):
            (proc / name).mkdir()
            (proc / name / "maps").write_bytes((b"0001-0020 r-xp 00 01:04 5" + image + b"\n") * 3)
        self.assertEqual(driver.host_processes(proc), [4, 9])
        with self.assertRaises(ValueError):
            driver.shared_identity(proc)
        (proc / "9" / "maps").write_bytes(b"")
        # A comm field may include spaces and closing parentheses.
        (proc / "4" / "stat").write_bytes(b"4 (host ) with space) S " + b"0 " * 18 + b"56789 99 0\n")
        self.assertEqual(driver.shared_identity(proc), (4, 56789))

    def test_persistent_shared_host_requires_identity_for_each_client(self):
        sample = paired_trace("shared")
        checked = audio.check_log(sample, "yabridge", "shared")
        self.assertEqual(len(checked["shared_host"]), 7)
        self.assertEqual(checked["shared_host"]["empty"], {"pid": 2, "start_ticks": 56789})
        self.assertEqual(sample.count("Finished initializing"), 2)
        for bad in (sample.replace("Finished initializing", "absent", 1),
                    sample.replace("Group host is up and running", "not confirmed"),
                    sample.replace("DUO_SHARED|reopen|2", "DUO_SHARED|reopen|7"),
                    sample.replace("DUO_SHARED|restored|2|56789", "DUO_SHARED|restored|2|98765"),
                    sample.replace("DUO_SHARED|bypass-pcm|2", "DUO_SHARED|bypass-pcm|7"),
                    sample.replace("DUO_SHARED|empty|2|56789", ""),
                    sample.replace("* Writing ", "not writing ", 1),
                    sample.replace("[Gain-reopen]", "[Gain-create]")):
            with self.assertRaises(ValueError):
                audio.check_log(bad, "yabridge", "shared")

    def test_shared_export_sample_at_writing_marker(self):
        wrapper = "/profile/test/home/.vst/yabridge/Gain.so"
        maps = "".join(f"100-200 r-xp 00 01:04 5 {path}\n" for path in (driver.BRIDGE, wrapper))
        captured = io.BytesIO()
        errors = io.TextIOWrapper(captured)

        def fake_child(cmd, **kwargs):
            self.assertEqual(cmd, [driver.EXPORT])
            # Simulate the CLI flushing stdout through its own file descriptor.
            os.write(kwargs["stdout"].fileno(), b"* Writing /profile/test/restored.wav\n* Done.\n")
            child = MagicMock(pid=321)
            child.__enter__.return_value = child
            child.poll.side_effect = [None, 0, 0]
            child.wait.return_value = 0
            return child

        with patch.object(driver, "ROOT", self.root), patch.object(driver.sys, "stderr", errors), \
                patch.object(Path, "read_text", return_value=maps), \
                patch.object(driver, "plugin_path", return_value=wrapper), \
                patch.object(driver, "shared_identity", return_value=(2, 56789)) as sample, \
                patch.object(driver.subprocess, "Popen", side_effect=fake_child):
            driver.run("restored", [driver.EXPORT], "yabridge", "shared")
            sample.assert_called_once_with(Path("/proc"))
        log = captured.getvalue().decode()
        self.assertIn("DUO_SHARED|restored|2|56789", log)
        self.assertIn("* Writing /profile/test/restored.wav\n* Done.", log)
        self.assertIn("AUDIO_END|restored", log)

    def test_reject_wrong_plugin_identity_curve_and_host_count(self):
        for group in ("native", "isolated", "shared"):
            host = "native" if group == "native" else "yabridge"
            args = audio.sandbox(self.root, self.root / "Studio", host, group)
            self.assertIn(str(audio.HERE / "session_audio_multi.lua"), args)
            good = paired_trace(group)
            state = audio.check_log(good, host, group)
            self.assertEqual(state["inserts"], {"Anna": "123", "Boris": "456"})
            for bad in (good.replace("reopen|Boris|456", "reopen|Boris|789"),
                        good.replace("Boris|456", "Boris|123"),
                        good.replace("|0.25|0.75", "|0.125|0.75", 1),
                        good.replace("DUO_HOSTS|reopen|", "DUO_HOSTS|reopen|2,2,"),
                        good.replace("DUO_HOSTS|create|", "absent")):
                with self.assertRaises(ValueError):
                    audio.check_log(bad, host, group)
            if group != "native":
                for bad in (good.replace("Gain-second-", "Gain-"), good.replace("Gain.dll", "other.dll"),
                            good.replace(audio.runner.HOSTING[group], "wrong", 1)):
                    with self.assertRaises(ValueError):
                        audio.check_log(bad, host, group)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--work", type=Path, required=True)
    WORK = cli.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
