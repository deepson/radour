#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic handoffs and host traces only. No compiler, sandbox, display, Wine or DAW."""
from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import subprocess
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location("resume", Path(__file__).with_name("resume_probe.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)

PROFILE = "/profile/share/dawlab9/windows/scan/" + "f"*64 + "/rev-" + "c"*32
WRAPPER = PROFILE + "/home/.vst/yabridge"
SHA = "b"*64


def log():
    rows = ["DAWLAB_PROFILE_OK", f"RESUME_PIN|{SHA}|{PROFILE}"]
    for phase, pid, hosts in (("create", 51, ("scanner", "first")), ("reopen", 63, ("second",)),
                             ("forgotten", 77, ())):
        rows.append(f"RESUME_ENTRY|{phase}|{pid}|" + (WRAPPER + ":/empty" if hosts else "/empty"))
        for host in hosts:
            for field, value in (("host", "/studio/runtime/yabridge/yabridge-host.exe"),
                                 ("library", "/studio/runtime/yabridge/libyabridge-vst2.so"),
                                 ("plugin", "/profile/wine/drive_c/Program Files/VstPlugins/Gain.dll"),
                                 ("plugin type", "VST2"), ("wine prefix", "/profile/wine <overridden>"),
                                 ("hosting mode", "individually, 64-bit")):
                rows.append(f"15:23:02 [Gain-{host}] {field}:    '{value}'")
        if hosts:
            rows += [f"DAWLAB_INSERT|{phase}|190|1279750193|0.375", f"DAWLAB_DONE|{phase}"]
        rows.append(f"RESUME_EXIT|{phase}|{pid}|remember" + (",confirmed" if hosts else ""))
    return "\n".join(rows) + "\n"


class Resume(unittest.TestCase):
    def setUp(self):
        deny = patch.object(subprocess, "Popen", side_effect=AssertionError("unexpected external process"))
        deny.start()
        self.addCleanup(deny.stop)

    def test_no_program_or_passthrough(self):
        base = ["--studio", "S", "--out", "O", "--xvfb", "X", "--manifest-sha256", SHA]
        self.assertFalse(probe.options(base).execute)
        for option in ("--exe", "--wine", "--prefix", "--gui", "--dll", "--", "--exec"):
            with self.subTest(option=option), redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                probe.options(base + [option, "another.exe"])

    def test_private_mounts_and_pins(self):
        cmd = probe.sandbox(Path("/scratch"), Path("/box"))
        self.assertEqual(cmd[0], "/usr/bin/bwrap")
        self.assertTrue({"--unshare-all", "--die-with-parent", "--clearenv", "--cap-drop",
                         "--new-session", "--dev", "--tmpfs", "/profile"} <= set(cmd))
        self.assertFalse({"--bind", "--share-net", "/home", "/etc", "/runtime", "/profile/share/yabridge"}
                         & set(cmd))
        mounts = {cmd[n+2]: cmd[n+1] for n, arg in enumerate(cmd) if arg == "--ro-bind"}
        self.assertEqual(mounts["/studio/start.sh"], "/box/start.sh")
        self.assertEqual(mounts[probe.GUI], "/scratch/receiver")
        self.assertEqual(mounts["/probe/fixture/Gain.dll"], "/scratch/probe/Gain64.dll")
        self.assertEqual(mounts["/studio/runtime"], "/scratch/runtime")
        self.assertLess(cmd.index("/studio/lib"), cmd.index(probe.GUI))
        self.assertIn("-nolisten tcp", cmd[-1])
        self.assertIn("DAWLAB_PROFILE_OK", cmd[-1])
        self.assertNotIn("export ", cmd[-1])
        self.assertEqual(probe.runner.sha(probe.HERE / "session.lua"), probe.LUA_SHA)
        for receiver in (True, False):
            source = probe.script(receiver)
            compile(source, "<staged>", "exec")
            self.assertIn("sandbox required", source)
            self.assertEqual("os.execv(" in source, receiver)

    def test_receiver_environment(self):
        regular = {"HOME": "/profile", "XDG_DATA_HOME": "/profile/share", "XDG_CONFIG_HOME": "/profile/config",
                   "XDG_CACHE_HOME": "/profile/cache", "ARDOUR_DLL_PATH": probe.LIB, "LD_LIBRARY_PATH": probe.LIB,
                   "ARDOUR_SELF": "/studio/start.sh", "DAWLAB_YABRIDGE_LIBDIR": probe.BRIDGE,
                   "LXVST_PATH": "/empty", "VST3_PATH": "/empty", "PATH": "/usr/bin:/bin"}
        live = dict(regular, DAWLAB_WINDOWS_VST2=WRAPPER, WINEPREFIX="/profile/wine",
                    WINELOADER=probe.WINE, WINESERVER=probe.WINE+"server", WINEDEBUG="-all",
                    LXVST_PATH=WRAPPER+":/empty", DAWLAB_WINDOWS_DATA_HOME="/profile/share",
                    PATH="/studio/runtime/yabridge:/studio/runtime/wine/bin:/usr/bin:/bin")
        probe.entry("create", live, WRAPPER)
        probe.entry("reopen", live, WRAPPER)
        probe.entry("forgotten", regular, WRAPPER)
        for key in live:
            with self.subTest(key=key), self.assertRaises(ValueError):
                probe.entry("reopen", {**live, key: "/elsewhere"}, WRAPPER)
        for key in ("WINEPREFIX", "DAWLAB_WINDOWS_VST2", "DAWLAB_WINDOWS_RESUME_SKIP"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                probe.entry("forgotten", {**regular, key: "leftover"}, WRAPPER)

    def test_no_arguments_and_no_rewriting_before_lua(self):
        stub = SimpleNamespace(environ={"LAB_RESUME_PHASE": "reopen", "LXVST_PATH": WRAPPER + ":/empty"},
                               getpid=lambda: 63, execv=Mock())
        profile = json.dumps({"scan": {"vst2": WRAPPER}}).encode()
        with patch.object(probe, "os", stub), patch.object(probe, "sys", SimpleNamespace(argv=[probe.GUI])), \
                patch.object(Path, "read_bytes", side_effect=[profile, b"unchanged"]), \
                patch.object(probe, "entry") as checked, redirect_stdout(io.StringIO()) as out:
            probe.receiver()
            checked.assert_called_once_with("reopen", stub.environ, WRAPPER)
            self.assertEqual(out.getvalue(), "RESUME_ENTRY|reopen|63|" + WRAPPER + ":/empty\n")
            stub.execv.assert_called_once_with(probe.LIB + "/luasession",
                                              [probe.LIB + "/luasession", "--", "/probe/session.lua", "reopen"])
            probe.sys.argv.append("unexpected")
            with self.assertRaises(ValueError):
                probe.receiver()
            stub.execv.assert_called_once()

    def test_observed_pid_must_confirm_exact_revision(self):
        argv = [probe.LIB + "/dawlab-launch-windows", "--wine", probe.WINE, "--prefix", probe.PREFIX,
                "--resume-confirmed", "--confirm-sha256", SHA]
        remember = [probe.LIB + "/dawlab-remember-windows", "--resume"]
        for last in (SHA, "f"*64):
            cmdlines = [("\0".join(["/usr/bin/python3", "-IB", *cmd]) + "\0").encode()
                        for cmd in (remember, argv[:-1] + [last])]
            with patch.object(subprocess, "Popen") as start, patch.object(Path, "read_bytes", side_effect=cmdlines), \
                    redirect_stdout(io.StringIO()) as out:
                child = start.return_value.__enter__.return_value
                child.pid = 63
                child.poll.side_effect = [None, None, 0]
                child.wait.return_value = 0
                if last == SHA:
                    probe.start("reopen", {}, SHA)
                    self.assertEqual(out.getvalue(), "RESUME_EXIT|reopen|63|remember,confirmed\n")
                else:
                    with self.assertRaisesRegex(ValueError, "evidence"):
                        probe.start("reopen", {}, SHA)
                start.assert_called_once_with(["/studio/start.sh"], env={"LAB_RESUME_PHASE": "reopen"})

    def test_three_starts(self):
        result = probe.validate(log())
        self.assertEqual(result["pids"], ["51", "63", "77"])
        self.assertEqual(result["insert"], "190")
        self.assertEqual(result["sha256"], SHA)
        self.assertEqual(len(result["hosts"]), 3)

    def test_incomplete_or_wrong_evidence(self):
        for old, new in (("reopen|63|remember,confirmed", "reopen|63|remember"),
                         ("RESUME_ENTRY|reopen|63", "RESUME_ENTRY|reopen|62"),
                         ("RESUME_ENTRY|forgotten|77|/empty", "RESUME_ENTRY|forgotten|77|" + WRAPPER),
                         ("RESUME_EXIT|forgotten", "[Gain-unwanted]\nRESUME_EXIT|forgotten"),
                         ("reopen|190", "reopen|191"), ("0.375", "0.5"), ("1279750193", "100"),
                         ("Gain-second] host:", "Gain-second] missing:"),
                         ("Gain-second]", "Gain-first]"), ("Gain.dll", "Foreign.dll"),
                         ("DAWLAB_DONE|reopen", ""), ("DAWLAB_PROFILE_OK", "")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                probe.validate(log().replace(old, new))
        with self.assertRaises(ValueError):
            probe.validate(log() + log())


if __name__ == "__main__":
    unittest.main(verbosity=2)
