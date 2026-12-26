#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build synthetic ELF inputs one at a time. Never load the resulting libraries."""

import argparse
import copy
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from studio_deps import (ARCH, PLAN, RUNTIME, WINE, analyze, build_list, digest, source_plan)


class Dependencies(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(self.root), "TMPDIR": str(self.root)}
        self.box = self.root / "box"
        self.platform = self.root / "platform"
        self.stage = self.root / "build"
        self.lib = self.platform / "files/lib" / f"{ARCH}-linux-gnu"
        self.engine = self.box / "lib/ardour9/probe.so"
        self.lib.mkdir(parents=True)
        (self.stage / "lib").mkdir(parents=True)
        (self.platform / "metadata").write_text(f"[Runtime]\nruntime={RUNTIME}\n")

    def compile(self, path, source, *args, soname=None):
        path.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["cc", "-nostdlib", "-fPIC", "-shared", "-Wl,-soname," + (soname or path.name),
                        "-x", "c", "-", "-o", path, *args],
                       input=source, cwd=self.root, env=self.env, text=True, check=True)

    def seal(self):
        files = [f for f in self.box.rglob("*") if f.is_file() and f.name != "SHA256SUMS"]
        (self.box / "SHA256SUMS").write_text("".join(f"{digest(f)}  {f.relative_to(self.box)}\n" for f in files))

    def leaf(self, folder, version="PROBE_1", soname=None, symbol="value"):
        script = self.root / "versions"
        script.write_text(f"{version} {{ global: {symbol}; local: *; }};\n")
        self.compile(folder / "libprobe.so.1", f"int {symbol}(void) {{return 1;}}",
                     "-Wl,--version-script=" + str(script), soname=soname)

    def link(self):
        self.leaf(self.root)
        self.compile(self.engine, "extern int value(void); int use(void){return value();}",
                     "-L", self.root, "-l:libprobe.so.1")
        self.seal()

    def test_strict_gate_and_versions(self):
        self.link()
        status = analyze(self.box, self.platform)["scopes"]["studio"]
        self.assertEqual(status["missing"]["libprobe.so.1"]["tags"], ["PROBE_1"])
        self.assertEqual(status["missing"]["libprobe.so.1"]["versioned_symbols"], ["value@PROBE_1"])
        cli = ["python3", "-B", PLAN.with_name("studio_deps.py"), self.box, self.platform,
               "--stage", self.stage, "--require-closed", "studio", "--output"]
        failed = subprocess.run([*cli, self.root / "failed"], env=self.env, capture_output=True)
        self.assertEqual(failed.returncode, 1)
        self.assertIn("studio", json.loads((self.root / "failed/build.json").read_text())["unmapped"])
        self.leaf(self.stage / "lib", version="PROBE_2")
        result = analyze(self.box, self.platform, self.stage)["scopes"]["studio"]
        self.assertFalse(result["closed"])
        self.assertEqual(result["abi_issues"][0]["missing_versions"], ["PROBE_1"])
        self.leaf(self.stage / "lib", symbol="unrelated")
        result = analyze(self.box, self.platform, self.stage)["scopes"]["studio"]
        self.assertEqual(result["abi_issues"][0]["missing_symbols"], ["value@PROBE_1"])
        self.leaf(self.stage / "lib", soname="libprobe.so.2")
        result = analyze(self.box, self.platform, self.stage)["scopes"]["studio"]
        self.assertEqual(result["abi_issues"][0]["found_soname"], "libprobe.so.2")
        self.leaf(self.stage / "lib")
        subprocess.run([*cli, self.root / "passed"], env=self.env, capture_output=True, check=True)
        self.leaf(self.lib)
        self.assertFalse(analyze(self.box, self.platform, self.stage)["scopes"]["studio"]["closed"])

    def test_private_rpath_and_second_level(self):
        self.leaf(self.lib / "private")
        self.compile(self.lib / "libconsumer.so.1", "extern int value(void); int use(void){return value();}",
                     "-L", self.lib / "private", "-l:libprobe.so.1", "-Wl,--disable-new-dtags",
                     f"-Wl,-rpath,/usr/lib/{ARCH}-linux-gnu/private")
        self.compile(self.engine, "extern int use(void); int entry(void){return use();}",
                     "-L", self.lib, "-l:libconsumer.so.1")
        self.seal()
        self.assertTrue(analyze(self.box, self.platform)["scopes"]["studio"]["closed"])
        (self.lib / "private/libprobe.so.1").unlink()
        gap = analyze(self.box, self.platform)["scopes"]["studio"]["missing"]["libprobe.so.1"]
        self.assertEqual(gap["roots"], ["box/lib/ardour9/probe.so"])
        self.assertEqual(gap["consumers"], [f"platform/lib/{ARCH}-linux-gnu/libconsumer.so.1"])

    def test_isolation_and_tamper(self):
        self.link()
        self.leaf(self.box / WINE)
        self.seal()
        result = analyze(self.box, self.platform)
        self.assertFalse(result["scopes"]["studio"]["closed"])
        self.assertTrue(result["scopes"]["wine"]["closed"])
        alias = self.stage / "lib/libprobe.so.1"
        alias.symlink_to(self.root / alias.name)
        with self.assertRaisesRegex(ValueError, "границу"):
            analyze(self.box, self.platform, self.stage)
        alias.unlink()
        self.leaf(self.stage / "lib")
        data = bytearray(alias.read_bytes())
        data[18:20] = b"\x00\x00"
        alias.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "ELF"):
            analyze(self.box, self.platform, self.stage)
        self.engine.write_bytes(self.engine.read_bytes() + b"tampered")
        with self.assertRaisesRegex(ValueError, "Изменён"):
            analyze(self.box, self.platform)

    def test_linux_plugin_factories(self):
        self.link()
        file = self.root / "plug.so"
        for kind, symbols in {"vst2": ["main"], "ladspa": ["ladspa_descriptor"], "lv2": ["lv2_descriptor"],
                              "vst3": ["GetPluginFactory", "ModuleEntry", "ModuleExit"]}.items():
            self.compile(file, "".join(f"int {name}(void) {{return 0;}}" for name in symbols))
            graphs = analyze(self.box, self.platform, plugin=(kind, file))["scopes"]
            self.assertTrue(graphs["plugin"]["closed"])
            self.assertFalse(graphs["studio"]["closed"])
        self.compile(file, "int ModuleEntry(void){return 1;} int GetPluginFactory(void){return 0;} int ModuleExit;")
        result = analyze(self.box, self.platform, plugin=("vst3", file))["scopes"]["plugin"]
        self.assertEqual(result["abi_issues"][0]["missing_entry"], "ModuleExit")

    def test_catalog(self):
        plan = json.loads(PLAN.read_bytes())
        owners = source_plan(plan)
        self.assertEqual(owners["libwebsockets.so.21"], "libwebsockets")
        self.assertEqual(owners["libswscale.so.10"], "ffmpeg")
        for field, value in [("after", ["glibmm"]), ("provides", ["libwebsockets.so.21"])]:
            bad = copy.deepcopy(plan)
            bad["build"][0][field] = value
            with self.assertRaises(ValueError):
                source_plan(bad)

    def test_real(self):
        if BOX is None:
            self.skipTest("Укажите --box и --platform для проверки коробки")
        report = analyze(BOX, PLATFORM)
        scopes = report["scopes"]
        main = scopes["studio"]
        self.assertEqual(len(main["roots"]), 73)
        self.assertEqual(len(main["edges"]), 158)
        self.assertEqual(len(main["missing"]), 22)
        self.assertEqual({k for k in main["missing"] if k.startswith("libpulse")}, set())
        self.assertEqual(main["missing"]["libjpeg.so.8"]["tags"], ["LIBJPEG_8.0"])
        self.assertEqual(len(main["missing"]["libwebsockets.so.21"]["roots"]), 2)
        self.assertEqual([i["missing_versions"] for i in main["abi_issues"]], [["CURL_OPENSSL_4"]] * 3)
        self.assertEqual(main["root_version_maxima"]["GLIBC"], "2.44")
        for group, count in {"builtin_lv2": 7, "backends": 4, "scanner": 2, "cli": 5, "suil": 2}.items():
            roots = [r for r in main["roots"].values() if r["group"] == group]
            self.assertEqual(len(roots), count)
            if group == "builtin_lv2":
                self.assertTrue(all(not r["missing"] and not r["unresolved_objects"] for r in roots))
        self.assertTrue(scopes["EQ10Q"]["closed"] and scopes["LSP"]["closed"])
        self.assertEqual(set(scopes["Calf"]["missing"]), {"libfluidsynth.so.3"})
        self.assertEqual(len(scopes["wine"]["missing"]), 11)
        self.assertFalse(scopes["wine"]["abi_issues"])
        self.assertEqual(len(scopes["wine"]["roots"]["box/runtime/yabridge/libyabridge-chainloader-vst3.so"]
                             ["required_functions"]), 3)
        self.assertEqual(scopes["wine"]["unresolved"]["box/runtime/yabridge/yabridge-host.exe.so"], ["WinMain"])
        build = build_list(report)
        self.assertFalse(build["unmapped"])
        self.assertEqual(len([job for job in build["jobs"] if "studio" in job["scopes"]]), 21)
        self.assertNotIn(str(BOX), json.dumps(report))
        self.assertNotIn(str(PLATFORM), json.dumps(report))


BOX = PLATFORM = None
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", type=Path)
    parser.add_argument("--platform", type=Path)
    args = parser.parse_args()
    if bool(args.box) != bool(args.platform):
        parser.error("Нужны оба пути")
    if args.box:
        BOX, PLATFORM = args.box.resolve(), args.platform.resolve()
    unittest.main(argv=[__file__], verbosity=2)
