#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic, disposable Studio packages. Never run any files in those packages."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import struct
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("lab_audit", Path(__file__).with_name("audit.py"))
audit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(audit)
LIB, DOC, LV2 = audit.LIB, audit.DOC, audit.LV2
APP = LIB + "ardour-9.8.10"


def elf(needed="libc.so.6", runpath="$ORIGIN", machine=62):
    # Minimal program headers plus a synthetic string table, no executable code.
    strings = f"\0{needed}\0{runpath}\0".encode()
    off = 64 + 2 * 56
    size = 5 * 16
    addr = off + size
    fields = [(5, addr), (10, len(strings)), (1, 1), (29, len(needed) + 2), (0, 0)]
    ident = b"\x7fELF\x02\x01\x01"
    header = struct.pack("<16sHHIQQQIHHHHHH", ident, 3, machine, 1, 0, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    load = struct.pack("<IIQQQQQQ", 1, 4, 0, 0, 0, addr + len(strings), addr + len(strings), 1)
    dyn = struct.pack("<IIQQQQQQ", 2, 4, off, off, 0, size, size, 1)
    return header + load + dyn + b"".join(struct.pack("<QQ", *pair) for pair in fields) + strings


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class TestAudit(unittest.TestCase):
    def write(self, name, data=b"fixture\n", mode=0o644):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data.encode() if isinstance(data, str) else data)
        path.chmod(mode)
        return path

    def link(self, name, dest):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(dest)

    def seal(self, count=8):
        links = sorted(p for p in self.root.rglob("*") if p.is_symlink())
        self.write(audit.LINKS, "".join(f"{p.relative_to(self.root)} -> {os.readlink(p)}\n" for p in links))
        self.write(audit.DEPS, f"fixture · Linux x86_64\nChecked {count} native ELF files on test.\nExternal\nlibc.so.6\n")
        rows = [f"{digest(p)}  {p.relative_to(self.root)}\n"
                for p in sorted(self.root.rglob("*")) if p.name != audit.SUMS and p.is_file()]
        self.write(audit.SUMS, "".join(rows))

    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name) / "Студия 01"
        self.root.mkdir()
        common = '''#!/bin/bash
readlink -f -- "$0"
export ARDOUR_DLL_PATH="$base/lib/ardour9"
export ARDOUR_DATA_PATH="$base/share/ardour9"
export ARDOUR_CONFIG_PATH="$base/etc/ardour9"
'''
        for name in audit.BASE:
            if name not in ("bin/ardour9", LIB + "libardour.so.3"):
                self.write(name)
        for script, end in zip(audit.LAUNCH, ("ardour-9.8.10", "luasession", "utils/${0##*/}")):
            self.write(script, common + 'exec "$ARDOUR_DLL_PATH/' + end + '" "$@"\n', 0o755)
        self.link("bin/ardour9", "../start.sh")
        self.link(LIB + "libardour.so.3", "libardour.so.3.0.0")
        for tool in audit.TOOLS:
            self.link("bin/" + tool, "../" + audit.LAUNCH[2])
            self.write(LIB + "utils/" + tool, elf(), 0o755)
        for name in (APP, LIB + "luasession", LIB + "backends/libdummy_audiobackend.so",
                     LIB + "libardour.so.3.0.0", LV2 + "a-eq.lv2/a-eq.so"):
            self.write(name, elf(), 0o755)
        self.write(LV2 + "a-eq.lv2/manifest.ttl", "lv2:binary <a-eq.so> .\n# ui:binary <missing.so> .\n")
        self.write(audit.EMPTY_FACTORY, "\n")
        self.seal()

    def report(self, **kw):
        return audit.Auditor().audit(self.root, **kw)

    def assertIssue(self, code, **kw):
        result = self.report(**kw)
        self.assertFalse(result["local"], result)
        self.assertIn(code, {s["code"] for s in result["findings"]}, result)

    def test_move_reproducibility_and_separate_modes(self):
        report = self.report()
        self.assertTrue(report["local"], report)
        self.assertFalse(report["redistributable"])
        self.assertEqual(report["stats"]["native_elf"], 8)
        self.root = self.root.rename(self.root.with_name("Moved Studio"))
        self.assertEqual(report, self.report())
        self.assertIssue("unexpected_manifest_digest", manifest_sha256="0" * 64)
        self.assertIssue("missing_lv2_manifest", require_lv2=True)
        self.assertIssue("missing_runtime_manifest", require_runtime=True)

    def test_no_package_execution(self):
        marker = self.root / "should-not-exist"
        self.write("bin/probe", "#!/bin/sh\ntouch '" + str(marker) + "'\n", 0o755)
        self.seal()
        self.report()
        self.assertFalse(marker.exists())

    def test_checksums_and_manifest_scope(self):
        path = self.root / "COPYING"
        row = digest(path) + "  COPYING\n"
        self.write("COPYING", "changed")
        self.assertIssue("checksum_mismatch")
        self.write("bin/junk")
        self.assertIssue("not_in_manifest")
        for extra in [row, row.replace("COPYING", "../outside"), row.replace("COPYING", "/root/path")]:
            self.seal()
            with (self.root / audit.SUMS).open("a") as out:
                out.write(extra)
            self.assertIssue("bad_checksum_manifest")

    def test_external_cycle_and_retargeted_links(self):
        link = self.root / "bin/ardour9"
        for dest, code in (("/outside", "external_reference"), ("../../outside", "external_reference"),
                           ("ardour9", "link_cycle"), ("unknown", "missing_link_target"),
                           ("ardour9-lua", "wrong_start_target")):
            link.unlink()
            self.link("bin/ardour9", dest)
            self.assertIssue(code)
        outside = self.root.parent / "outside"
        outside.mkdir()
        self.link("share/external", "../../outside")
        self.assertIssue("external_reference")

    def test_private_artifacts_never_listed(self):
        self.write("share/Examples/Personal Recording.ardour")
        self.write("runtime/drive_c/private.txt")
        self.write("share/extra/voice.wav")
        self.write("etc/ardour9/.config/ardour9/instant.xml")
        self.write(audit.EMPTY_FACTORY, "personal")
        self.seal()
        self.assertIssue("private_or_unexpected_entry")
        self.assertIssue("nonempty_plugin_profile")
        report = json.dumps(self.report())
        self.assertNotIn("Recording", report)
        self.assertNotIn("private.txt", report)

    def test_absolute_paths_are_not_echoed(self):
        self.write("share/ardour9/old.svg", '<svg export-filename="/home/fictional-person/project"/>')
        self.seal()
        self.assertIssue("home_reference")
        self.assertNotIn("fictional-person", json.dumps(self.report()))
        self.write("etc/ardour9/system_config", "path=/usr/local/lib/ardour9")
        self.seal()
        self.assertIssue("absolute_install_path")

    def test_fifo_hardlink_and_non_executable(self):
        os.mkfifo(self.root / "bin/pipe")
        os.link(self.root / "COPYING", self.root / "bin/link")
        (self.root / APP).chmod(0o644)
        self.assertIssue("special_or_hardlinked_file")
        self.assertIssue("invalid_executable")

    def test_dynamic_table_and_elf_machine(self):
        for body, code in [(elf(machine=183), "wrong_elf_arch"),
                           (elf(needed="/absolute/libc.so.6"), "invalid_needed"),
                           (elf(needed="lib__absent_demo__.so.9"), "missing_host_library"),
                           (elf(runpath="/tmp/build"), "nonportable_rpath"),
                           (elf(runpath="$ORIGIN/../../../external"), "external_reference"),
                           (elf()[:160], "truncated_elf")]:
            self.write(APP, body, 0o755)
            self.seal()
            self.assertIssue(code)

    def test_lv2_rebased_inventory_and_broken_reference(self):
        folder = "lsp-plugins.lv2/"
        dll = self.write(LV2 + folder + "dsp.so", elf())
        ttl = self.write(LV2 + folder + "manifest.ttl", "lv2:binary <dsp.so> .")
        items = {"lib/lv2/" + folder + p.name: {"sha256": digest(p), "size": p.stat().st_size}
                 for p in (ttl, dll)}
        pack = {"plugins": ["urn:test"], "interfaces": {}, "binaries": {"dsp.so": {"needed": ["libc.so.6"]}}}
        meta = {"schema": 1, "lv2_path": "lib/lv2", "files": items, "plugins": 1, "bundles": {folder[:-1]: pack}}
        self.write(audit.LINFO, json.dumps(meta))
        self.seal(9)
        valid = self.report(require_lv2=True)
        self.assertTrue(valid["local"], valid)
        ttl.write_text("lv2:binary <missing.so> .")
        self.seal(9)
        self.assertIssue("component_hash_size_or_mode")
        self.assertIssue("invalid_lv2_reference")

    def test_runtime_partial_hash_mode(self):
        items = {}
        for file in audit.RUNTIME["dxvk"]:
            rel = "runtime/dxvk/" + file
            p = self.write(rel, b"MZ" + bytes(58) + struct.pack("<I", 64) + b"PE\0\0\x64\x86" + bytes(18))
            items[rel] = dict(sha256=digest(p), mode=0o644, size=p.stat().st_size)
        meta = {"schema": 1, "platform": "linux-x86_64", "files": items,
                "components": {"dxvk": {"path": "runtime/dxvk", "version": "2", "host_sonames": []}},
                "missing": sorted(audit.RUNTIME.keys() - {"dxvk"}),
                "missing_host_abi": [], "missing_host_libraries": [], "missing_materials": [], "complete": False}
        index = self.write(audit.RINFO, json.dumps(meta))
        self.write(audit.RINFO + ".sha256", digest(index) + "  runtime.json\n")
        self.seal()
        self.assertTrue(self.report()["local"])
        self.assertIssue("runtime_partial", require_runtime=True)
        p.chmod(0o755)
        self.assertIssue("component_hash_size_or_mode")
        p.write_bytes(b"MZinvalid")
        self.assertIssue("invalid_windows_header")
        index.write_text("{}")
        self.seal()
        self.assertIssue("runtime_manifest_hash")


if __name__ == "__main__":
    unittest.main()
