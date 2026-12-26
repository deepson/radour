# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline fixtures for rt_check. No audio backend or compatibility layer required."""
import contextlib
import gzip
import io
import json
import os
from pathlib import Path
import re
import stat
import unittest
from unittest.mock import patch

import rt_check as rt


class Audio(unittest.TestCase):
    def test_deadlines(self):
        a = rt.audio(48000, 64)
        self.assertAlmostEqual(a["period_us"], 1333.333333)
        self.assertEqual(a["cycles_per_second"], 750)
        self.assertTrue(a["alsa_candidate"])
        self.assertIsNone(a["device_supported"])
        self.assertEqual(len(a["compare_at_requested_rate"]), 5)
        self.assertTrue(rt.audio(48000, 131)["dummy_listed"])
        self.assertFalse(rt.audio(48000, 131)["alsa_candidate"])
        self.assertFalse(rt.audio(64000, 128)["dummy_listed"])

    def test_catalog_matches_local_backends(self):
        root = Path(__file__).absolute().parents[3] / "libs/backends"
        dummy = (root / "dummy/dummy_audiobackend.cc").read_text()
        alsa = (root / "alsa/alsa_audiobackend.cc").read_text()
        for var, name, dummy_values, alsa_values in (
                ("sr", "rates", rt.RATES, rt.RATES),
                ("bs", "sizes", rt.BLOCKS, rt.ALSA_BLOCKS)):
            values = re.findall(rf"\b{var}\.push_back \((\d+)(?:\.0)?\);", dummy)
            self.assertEqual(tuple(map(int, values)), dummy_values)
            values = re.search(rf"avail_{name}\[\] = \{{([^}}]+)\}}", alsa)[1]
            self.assertEqual(tuple(int(float(v)) for v in values.split(",")), alsa_values)

    def test_invalid_args_before_probe(self):
        for arg in ("--sample-rate", "--block-size"):
            for value in ("0", "-1", "3.5", "2147483648"):
                with patch("sys.argv", ["rt_check.py", arg, value]), patch.object(rt, "collect") as probe:
                    with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as exc:
                        rt.main()
                    self.assertEqual(exc.exception.code, 2)
                    probe.assert_not_called()


class Sources(unittest.TestCase):
    def test_kernel(self):
        files = {"/proc/config.gz": "CONFIG_PREEMPT_RT=y\nCONFIG_NTSYNC=m\n"
                 "# CONFIG_RT_GROUP_SCHED is not set\nCONFIG_SECRET=redacted",
                 "/sys/kernel/realtime": "0", "/proc/sys/kernel/sched_rt_runtime_us": "-1"}
        k = rt.kernel(files.get)
        self.assertIs(k["realtime"], False)
        self.assertEqual(k["rt_runtime_us"], -1)
        self.assertEqual(k["config"]["PREEMPT_RT"], "y")
        self.assertEqual(k["config"]["RT_GROUP_SCHED"], "n")
        self.assertEqual(k["config"]["NTSYNC"], "m")
        self.assertIsNone(k["config"]["FUTEX_PI"])
        self.assertNotIn("SECRET", str(k))

    def test_config_decode(self):
        for data, expected in ((gzip.compress(b"CONFIG_PREEMPT=y\n"), "y"),
                               (b"bad", None), (gzip.compress(b"x" * 2100000), None)):
            with patch("builtins.open", return_value=io.BytesIO(data)):
                self.assertEqual(rt.kernel(rt.read)["config"]["PREEMPT"], expected)

    def test_frequencies(self):
        def read(path):
            self.assertRegex(path, r"^/sys/devices/system/cpu/cpu[27]/cpufreq/")
            if path.endswith("cur_freq"):
                return "4000" if "cpu2/" in path else "2000"
            if path.endswith("available_governors"):
                return "powersave performance"
            return "invalid/data"

        result = rt.cpufreq(read, {7, 2})
        self.assertEqual(result["scaling_available_governors"], ["performance", "powersave"])
        self.assertEqual(result["scaling_cur_freq_khz"], {"min": 2000, "max": 4000, "readings": 2})
        self.assertIsNone(result["scaling_driver"])

    def test_system_layout(self):
        def probe(path, mode):
            self.assertRegex(path, "^/(usr|lib|lib64)/")
            if path.endswith("libwine.so.1"):
                return None
            return path in ("/usr/lib/wine/x86_64-unix/ntdll.so", "/usr/bin/wine",
                            "/usr/bin/yabridge-host.exe", "/usr/lib/libyabridge-vst3.so")

        files = rt.components(probe)
        self.assertIsNone(files["libwine"])
        self.assertTrue(files["wine_ntdll_unix"])
        self.assertTrue(files["wine"])
        self.assertTrue(files["yabridge_host"])
        self.assertTrue(files["yabridge_vst3"])
        self.assertFalse(files["yabridge_clap"])
        self.assertFalse(files["proton"])

    def test_symlinks_do_not_probe_private_files(self):
        def lstat(path):
            self.assertIn(path, ("/usr", "/usr/bin", "/usr/bin/wine", "/usr/bin/wine64"))
            mode = {"/usr/bin/wine": stat.S_IFLNK, "/usr/bin/wine64": stat.S_IFREG}
            return os.stat_result((mode.get(path, stat.S_IFDIR),) + (0,) * 9)

        for link, result in (("/home/private/bin/wine", None), ("../../home/private", None),
                             ("wine", None), ("wine64", True)):
            with patch("os.lstat", lstat), patch("os.readlink", return_value=link), \
                    patch("os.access", return_value=True) as access:
                self.assertIs(rt.public_file("/usr/bin/wine", os.X_OK), result)
                if result:
                    access.assert_called_once_with("/usr/bin/wine64", os.X_OK)
                else:
                    access.assert_not_called()

    def test_scheduler(self):
        with patch.object(rt, "capabilities", return_value=(1 << 14) | (1 << 23)), \
                patch("resource.getrlimit", return_value=(0, rt.resource.RLIM_INFINITY)), \
                patch("os.sched_getscheduler", return_value=0x40000001), \
                patch("os.sched_get_priority_min", return_value=1), \
                patch("os.sched_get_priority_max", return_value=99):
            s = rt.scheduler({0})
        self.assertEqual(s["policy"], "FIFO")
        self.assertTrue(s["reset_on_fork"])
        self.assertTrue(s["cap_sys_nice"])
        self.assertTrue(s["cap_ipc_lock"])
        self.assertEqual(s["alsa_default_fifo"], {"main": 80, "proc": 78})
        self.assertEqual(s["rtprio"], {"soft": 0, "hard": "unlimited"})

    def test_collection_scope(self):
        def fake_open(path, mode):
            self.assertEqual(mode, "rb")
            if path == "/proc/self/status":
                return io.BytesIO(b"Name:\tprivate\nCapEff:\t00004000\n")
            self.assertRegex(path, r"^(/proc/config\.gz|/proc/sys/kernel/sched_rt_(runtime|period)_us"
                                   r"|/sys/kernel/realtime|/sys/devices/system/cpu/cpu0/cpufreq/\w+)$")
            raise FileNotFoundError

        def fake_stat(path):
            self.assertIn(path, ("/usr", "/lib", "/lib64"))
            raise FileNotFoundError

        with patch("builtins.open", fake_open), patch("os.lstat", fake_stat), \
                patch("os.sched_getaffinity", return_value={0}):
            report = rt.collect(48000, 128)
        self.assertTrue(report["scheduler"]["cap_ipc_lock"])
        self.assertFalse(report["scheduler"]["cap_sys_nice"])
        self.assertNotIn("private", json.dumps(report))

    def test_denied_sources_json(self):
        out = io.StringIO()
        with patch("sys.argv", ["rt_check.py", "--json", "--block-size", "96"]), \
                patch("builtins.open", side_effect=PermissionError("/home/secret")), \
                patch("os.lstat", side_effect=PermissionError("/home/secret")), \
                patch("resource.getrlimit", side_effect=PermissionError()), \
                patch("os.sched_getaffinity", side_effect=PermissionError()), \
                contextlib.redirect_stdout(out):
            rt.main()
        report = json.loads(out.getvalue())
        self.assertNotIn("secret", out.getvalue())
        self.assertEqual(report["schema_version"], 1)
        self.assertIsNone(report["components"]["wine"])
        self.assertIsNone(report["scheduler"]["cap_sys_nice"])
        self.assertEqual(report["audio"]["period_us"], 2000)
        self.assertIn("rtprio_unknown", [w["code"] for w in report["warnings"]])


class Warnings(unittest.TestCase):
    def setUp(self):
        self.s = {"rtprio": {"soft": 80}, "memlock_bytes": {"soft": 768},
                  "rttime_us": {"soft": "unlimited"}, "allowed_cpus": 4,
                  "cap_sys_nice": False, "cap_ipc_lock": False, "alsa_default_fifo": {"main": 80}}
        self.k = {"rt_runtime_us": 950000, "rt_period_us": 1000000, "realtime": False}
        self.f = {"scaling_cur_freq_khz": {"readings": 4}, "energy_performance_preference": None}
        self.files = rt.components(lambda path, mode: "libwine" not in path)

    def codes(self, block=64):
        return {w["code"] for w in rt.warnings(self.s, self.k, self.f, self.files,
                                              rt.audio(48000, block), 1024)}

    def test_limits_and_caps(self):
        self.assertEqual(self.codes(), set())
        self.s["rtprio"]["soft"] = 79
        self.s["memlock_bytes"]["soft"] = 767
        self.assertEqual(self.codes(), {"rtprio_low", "memlock_limited"})
        self.s.update(cap_sys_nice=True, cap_ipc_lock=True)
        self.assertEqual(self.codes(), set())
        self.s.update(cap_sys_nice=False, cap_ipc_lock=False)
        self.s["rtprio"]["soft"] = self.s["memlock_bytes"]["soft"] = "unlimited"
        self.assertEqual(self.codes(), set())

    def test_rt_budget(self):
        for runtime, code in ((-1, "rt_no_reserve"), (1000000, "rt_no_reserve"),
                              (0, "rt_zero"), (None, "rt_budget_unknown")):
            self.k["rt_runtime_us"] = runtime
            self.assertEqual(self.codes(), {code})

    def test_short_cycle_and_partial_bridge(self):
        self.files["yabridge_host_so"] = False
        self.f["scaling_cur_freq_khz"]["readings"] = 2
        self.assertEqual(self.codes(48), {"frequency_partial", "short_cycle",
                                          "dummy_unlisted", "host_so_unconfirmed"})


if __name__ == "__main__":
    unittest.main()
