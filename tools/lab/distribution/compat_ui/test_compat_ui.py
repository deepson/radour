#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic offline UI inventory, ELF versioning and launcher cases. No ELF is run."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from audit_ui import MODULES, UI, X11, audit, routes
from native import Resolver
from inheritance import filter_evidence


class Compatibility(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()
        self.studio = self.root / "Студия 51"
        self.lib = self.studio / "lib/ardour9"
        self.bundle = self.lib / "LV2/test.lv2"
        self.host = self.root / "system"
        self.bundle.mkdir(parents=True)
        self.host.mkdir()
        (self.studio / "share/dawlab").mkdir(parents=True)
        self.index = {"schema": 1, "plugins": 1, "bundles": {"test.lv2": {
            "plugins": ["urn:p"], "interfaces": {"urn:p": ["ui.so"]},
            "binaries": {"ui.so": {}, "dsp.so": {}}}}}
        (self.studio / "share/dawlab/lv2.json").write_text(json.dumps(self.index))
        self.view = dict(types=[UI + "X11UI"], binaries=["ui.so"], status="candidate")
        self.inventory = dict(schema=1, plugins=[dict(bundle="test.lv2", uri="urn:p",
                              dsp=["dsp.so"], editors=[self.view], status="candidate")])
        (self.studio / "start.sh").write_text('''export ARDOUR_DLL_PATH="$base/lib/ardour9"
export SUIL_MODULE_DIR="$ARDOUR_DLL_PATH"
export LD_LIBRARY_PATH="$ARDOUR_DLL_PATH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export GTK_PATH="$ARDOUR_DLL_PATH"
''')

    def make(self, output, symbol, dependency=None, version=None):
        flags = []
        code = ""
        if dependency:
            flags += ["-Wl,--no-as-needed", "-L", self.host, "-l:" + dependency]
            code = "extern int api(void);"
        if version:
            script = self.root / "symbols.map"
            script.write_text(version + " { global: api; };")
            flags += ["-Xlinker", "--version-script=" + str(script)]
        code += "int " + symbol + "(void) {return " + ("api()" if dependency else "7") + ";}"
        subprocess.run(["cc", "-nostdlib", "-shared", "-fPIC", "-Wl,-soname," + output.name, "-x", "c",
                        "-", "-o", output, *flags], input=code, text=True, cwd=self.root, check=True,
                       env=dict(PATH="/usr/bin:/bin", HOME=str(self.root), TMPDIR=str(self.root)))

    def fixture(self):
        self.make(self.lib / "ardour-9.8.10", "studio")
        for name, symbol in MODULES.items():
            self.make(self.lib / name, symbol)
        self.make(self.bundle / "dsp.so", "lv2_descriptor")
        self.make(self.host / "libGL.so.1", "api", version="TEST_2")
        self.make(self.bundle / "ui.so", "lv2ui_descriptor", "libGL.so.1")

    def report(self, external=None):
        return audit(self.studio, self.inventory, [self.host], external)

    def test_graph_and_missing_versions(self):
        self.fixture()
        data = self.report()
        self.assertEqual(data["issues"], [])
        self.assertEqual(data["extra_over_studio"], ["libGL.so.1"])
        self.make(self.host / "libGL.so.1", "api", version="TEST_1")
        self.assertIn("ui: missing version: ui.so -> libGL.so.1 (TEST_2)", self.report()["issues"])
        (self.host / "libGL.so.1").unlink()
        self.assertIn("ui: missing: ui.so -> libGL.so.1", self.report()["issues"])

    def test_native_chain_and_ambiguous_toolkit(self):
        self.fixture()
        self.make(self.host / "libxcb.so.1", "api")
        self.make(self.host / "libQt5Widgets.so.5", "api", "libxcb.so.1")
        self.make(self.bundle / "ui.so", "lv2ui_descriptor", "libQt5Widgets.so.5")
        (self.host / "libxcb.so.1").unlink()
        data = self.report()
        self.assertEqual(data["toolkit"], ["libQt5Widgets.so.5"])
        self.assertIn("ui: missing: libQt5Widgets.so.5 -> libxcb.so.1", data["issues"])

    def test_wrapper_symbols_and_symlink_escape(self):
        self.fixture()
        (self.lib / X11).unlink()
        self.assertIn("missing component: " + X11, self.report()["issues"])
        self.make(self.lib / X11, "other")
        self.assertIn(X11 + ": missing export suil_wrapper_new", self.report()["issues"])
        (self.lib / X11).unlink()
        (self.lib / X11).symlink_to(self.host / "libGL.so.1")
        with self.assertRaisesRegex(ValueError, "external alias"):
            self.report()

    def test_missing_ui_and_wrong_entry_point(self):
        self.fixture()
        (self.bundle / "ui.so").unlink()
        self.assertIn("missing component: LV2/test.lv2/ui.so", self.report()["issues"])
        self.make(self.bundle / "ui.so", "lv2_descriptor")
        self.assertIn("LV2/test.lv2/ui.so: missing export lv2ui_descriptor", self.report()["issues"])

    def test_non_x11_or_wrong_manifest(self):
        for kind in ("GtkUI", "Gtk3UI", "Qt4UI", "Qt5UI", "Qt6UI"):
            self.view["types"] = [UI + kind]
            self.assertTrue(routes(self.index, self.inventory)["issues"])
        self.view["binaries"] = ["unexpected.so"]
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            routes(self.index, self.inventory)

    def test_path_override_for_wine_and_external_host(self):
        self.fixture()
        external = self.root / "external"
        self.make(external, "consumer", "libGL.so.1")
        for relative in ("runtime/wine/bin/wine", "runtime/yabridge/yabridge-host.exe.so",
                         "runtime/wine/lib/wine/x86_64-unix/winex11.so",
                         "runtime/wine/lib/wine/x86_64-unix/opengl32.so"):
            file = self.studio / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(external, file)
        (self.studio / "runtime/yabridge/yabridge-host.exe").write_text(
            '#!/bin/sh\nWINEDLLPATH="$appdir:$WINEDLLPATH"\nexec "$WINELOADER" "$@"\n')
        self.make(self.lib / "libGL.so.1", "api", version="WRONG")
        data = self.report(external)
        for key in ("wine_model", "external_model"):
            model = data["inheritance"][key]
            self.assertEqual(model["studio_overrides"], ["libGL.so.1"])
            self.assertEqual(model["clean_issues"], [])
            self.assertTrue(model["inherited_issues"])
            self.assertIn("potential Studio override in " + key, data["issues"])
        self.assertTrue(data["inheritance"]["yabridge_shell"]["exec_wine"])

    def test_external_private_search_is_separate(self):
        self.fixture()
        external = self.root / "other-host"
        self.make(external, "consumer", "libGL.so.1")
        private = self.root / "private"
        private.mkdir()
        self.make(private / "libGL.so.1", "api", version="TEST_2")
        self.make(self.lib / "libGL.so.1", "api", version="TEST_1")
        data = audit(self.studio, self.inventory, [self.host], external, [private])
        model = data["inheritance"]["external_model"]
        self.assertEqual(model["also_in_private_dirs"], ["libGL.so.1"])
        self.assertEqual(model["clean_issues"], [])
        self.assertTrue(model["inherited_issues"])

    def test_static_filters_and_changed_launch(self):
        whitelist = """def plan(environ):
    keys = ('HOME', 'LD_PRELOAD')
    env = {k:v for k,v in environ.items() if k in keys or k.startswith('LC_')}
"""
        self.assertEqual(filter_evidence(whitelist, "plan"), ["LD_PRELOAD"])
        self.assertIsNone(filter_evidence("def plan(environ): return environ", "plan"))
        launch = """def studio_environment(parent):
    env = {k:v for k,v in parent.items() if not k.startswith(('LD_',)) and k not in ('GTK_PATH',)}
"""
        remaining = filter_evidence(launch, "studio_environment")
        self.assertNotIn("LD_AUDIT", remaining)
        self.assertNotIn("GTK_PATH", remaining)
        self.assertIn("QT_PLUGIN_PATH", remaining)
        self.fixture()
        (self.lib / "dawlab-installer").write_text(whitelist)
        (self.studio / "start.sh").write_text('export SUIL_MODULE_DIR=""\n')
        data = self.report()
        self.assertIn("installer whitelist admits loader overrides", data["issues"])
        self.assertIn("unrecognized Suil module directory", data["issues"])

    def test_reject_host_alias_outside_roots(self):
        (self.host / "libGL.so.1").symlink_to(self.studio / "start.sh")
        with self.assertRaisesRegex(ValueError, "outside search roots"):
            Resolver(self.studio, [self.host]).host("libGL.so.1")


if __name__ == "__main__":
    unittest.main()
