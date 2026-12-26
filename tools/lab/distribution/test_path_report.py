#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline ELF fixtures. Only the compilers and the diagnostic CLI run, never the outputs."""
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

import build_env
import path_report as paths


def tiny_elf(payload):
    """ELF32 big endian with a .rodata section and a fileless .bss."""
    ident = b"\x7fELF\1\2\1" + bytes(9)
    names = b"\0.shstrtab\0.rodata\0.bss\0"
    section_start = 52
    name_start = section_start + 4 * 40
    offset = name_start + len(names)

    def section(name, kind, start, size):
        return struct.pack(">10I", names.index(name), kind, 0, 0, start, size, 0, 0, 1, 0)

    return (ident + struct.pack(">HHIIIIIHHHHHH", 1, 20, 1, 0, 0, section_start, 0, 52, 0, 0, 40, 4, 1)
            + bytes(40) + section(b".shstrtab", 3, name_start, len(names))
            + section(b".rodata", 1, offset, len(payload)) + section(b".bss", 8, offset, 4096)
            + names + payload)


def home_markers(path):
    # The caller's temporary root may already contain one or more markers.
    raw = os.fsencode(path)
    return sum(raw.startswith(paths.HOME, i) for i in range(len(raw)))


class TestPaths(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()
        self.source = self.root / "home" / "Тест сборки"
        self.source.mkdir(parents=True)
        self.out = self.root / "app"
        self.env = dict(PATH="/usr/bin:/bin", HOME=str(self.root), TMPDIR=str(self.root),
                        LC_ALL="C.UTF-8")

    def cli(self, *args):
        return subprocess.run([sys.executable, "-B", paths.__file__, *args], cwd=self.root,
                              env=self.env, text=True, capture_output=True)

    def compile(self, compiler, *flags, code=None):
        source = self.source / ("main.cc" if compiler == "c++" else "main.c")
        source.write_text(code or 'const char *where = __FILE__; int main(void) { return !where; }\n')
        subprocess.run([compiler, "-g", "-O0", *flags, source, "-o", self.out], cwd=self.source,
                       env=self.env, check=True)
        return paths.report(self.out)

    def test_c_and_cpp_prefix_maps(self):
        for compiler in ("cc", "c++"):
            with self.subTest(compiler=compiler):
                before = self.compile(compiler)
                self.assertIn("debug", before["cause_counts"])
                self.assertIn("source", before["cause_counts"])
                debug = self.compile(compiler, f"-fdebug-prefix-map={self.source}=src")
                self.assertNotIn("debug", debug["cause_counts"])
                self.assertIn("source", debug["cause_counts"])
                mapped = self.compile(compiler, f"-ffile-prefix-map={self.source}=src")
                self.assertEqual(mapped["rule_counts"], {})
                self.assertIn(b"src/main.c", self.out.read_bytes())
                self.assertNotIn(os.fsencode(self.source), self.out.read_bytes())

    def test_configured_strings_survive_compiler_maps(self):
        mapping = f"-ffile-prefix-map={self.source}=src"
        code = '''const char *locale = LOCALEDIR;
const char *module = MODULEDIR;
const char *config = "Install prefix: " PREFIX "\\nC compiler flags: ['-I" PREFIX "']";
int main(void) { return !locale; }
'''
        def build(prefix):
            return self.compile("cc", mapping, f'-DPREFIX="{prefix}"',
                                f'-DLOCALEDIR="{prefix}/share/ardour9/locale"',
                                f'-DMODULEDIR="{prefix}/lib/ardour9"', code=code)
        n = home_markers(self.source)
        self.assertEqual(build(self.source)["cause_counts"],
                         dict(locale_dir=n, module_dir=n, config_prefix=n, config_flags=n))
        self.assertEqual(build("/opt/studio")["rule_counts"], {})
        self.assertEqual(paths.report(self.out, [b"/opt/studio"])["rule_counts"], {"prefix#1": 4})

    @unittest.skipUnless(os.environ.get("PATH_REPORT_RUSTC"), "set PATH_REPORT_RUSTC to a local rustc binary")
    def test_rust_registry(self):
        rustc = Path(os.environ["PATH_REPORT_RUSTC"])
        self.assertTrue(rustc.is_absolute())
        self.assertNotEqual(rustc.resolve().name, "rustup")
        registry = self.source / "cargo/registry/src"
        source = registry / "test-v1/lib.rs"
        source.parent.mkdir(parents=True)
        source.write_text('''#![no_std]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
#[no_mangle]
pub extern "C" fn source() -> *const u8 { file!().as_ptr() }
''')
        def build(*flags):
            subprocess.run([rustc, "--crate-type=cdylib", "-C", "panic=abort", "-C", "opt-level=2",
                            *flags, source, "-o", self.out], env=self.env, cwd=self.root, check=True)
            return paths.report(self.out)
        self.assertEqual(build()["cause_counts"], {"rust_registry": home_markers(source)})
        self.assertEqual(build(f"--remap-path-prefix={registry}=vendor")["rule_counts"], {})
        self.assertIn(b"vendor/test-v1/lib.rs", self.out.read_bytes())
        alias = self.root / "ссылка на исходники"
        alias.symlink_to(self.source)
        changes = build_env.overlay(alias, self.env, cargo_home=alias / "cargo")
        flags = changes["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertEqual(build(*flags)["rule_counts"], {})
        self.assertIn(b"vendor/test-v1/lib.rs", self.out.read_bytes())

    def test_dynamic_search_and_additional_prefix(self):
        for dtags in ("--enable-new-dtags", "--disable-new-dtags"):
            result = self.compile("cc", f"-ffile-prefix-map={self.source}=src",
                                  f"-Wl,{dtags},-rpath,$ORIGIN:/opt/custom:/home/hidden")
            self.assertEqual(result["rule_counts"], dict(home_reference=1, absolute_rpath=2))
            self.assertEqual(result["cause_counts"], dict(link_search=3))
            self.assertEqual(result["files"][0]["matches"][0]["section"], ".dynstr")
            proc = self.cli(self.out, "--prefix", "/opt/custom", "--json")
            self.assertEqual(proc.returncode, 1)
            self.assertNotIn("/opt/custom", proc.stdout)
            self.assertNotIn("hidden", proc.stdout)
            self.assertEqual(json.loads(proc.stdout)["rule_counts"]["prefix#1"], 1)
        self.assertEqual(self.compile("cc", f"-ffile-prefix-map={self.source}=src",
                                      "-Wl,-rpath,$ORIGIN/../lib")["status"], 0)

    def test_markers_and_offsets(self):
        payload = b"\0".join(paths.HOME + paths.SYSTEM)
        data = tiny_elf(payload)
        groups, notes = paths.inspect(data, ())
        self.assertEqual(notes, [])
        self.assertEqual(groups[0]["section"], ".rodata")
        self.assertEqual(groups[0]["count"], 6)
        self.assertEqual(groups[0]["offsets"], [data.index(marker) for marker in paths.HOME[:4]])
        self.assertEqual(sum(g["count"] for g in groups), 8)

    def test_directory_redaction_links_and_stability(self):
        folder = self.root / "каталог"
        folder.mkdir()
        target = folder / "test.so"
        target.write_bytes(tiny_elf(b"/home/private-marker/cargo/registry/src/v/file.rs\0" * 7))
        (folder / "alias").symlink_to(target)
        (folder / "loop").symlink_to(self.root)
        (folder / "plain").write_bytes(b"/home/private-marker")
        os.mkfifo(folder / "fifo")
        digest = hashlib.sha256(target.read_bytes()).digest()
        first = self.cli("--studio", folder, "--json")
        self.assertEqual(first.returncode, 1)
        self.assertEqual(first.stdout, self.cli(folder, "--json").stdout)
        self.assertNotIn("private-marker", first.stdout)
        self.assertNotIn(str(self.root), first.stdout)
        report = json.loads(first.stdout)
        self.assertEqual(report["cause_counts"], dict(rust_registry=7))
        self.assertEqual(report["elf_files"], 1)
        self.assertEqual(hashlib.sha256(target.read_bytes()).digest(), digest)
        self.assertEqual(self.cli(folder / "alias").returncode, 2)

    def test_nested_markers_via_directory_alias(self):
        folder = self.root / "home/home/Проект"
        folder.mkdir(parents=True)
        alias = self.root / "Вход в проект"
        alias.symlink_to(folder)
        name = "мой файл.so"
        text = "/home/home/Сборка/home/тест/main.cc".encode()
        raw = tiny_elf(text)
        (folder / name).write_bytes(raw)
        (folder / "внешний каталог").symlink_to(self.source)
        (self.source / "other.so").write_bytes(raw)
        proc = self.cli("--studio", alias, "--prefix", "/home/", "--json")
        self.assertEqual(proc.returncode, 1)
        result = json.loads(proc.stdout)
        self.assertEqual(result["elf_files"], 1)
        self.assertEqual(result["files"][0]["file"], name)
        self.assertEqual(result["rule_counts"], {"home_reference": 3, "prefix#1": 3})
        self.assertEqual(result["cause_counts"], {"source": 6})
        offsets = [raw.index(b"/home/"), raw.index(b"/home/") + 5, raw.rindex(b"/home/")]
        for group in result["files"][0]["matches"]:
            self.assertEqual(group["offsets"], offsets)
        self.assertNotIn("Сборка", proc.stdout)
        self.assertEqual(proc.stdout, self.cli(folder, "--prefix", "/home/", "--json").stdout)

    def test_broken_and_recursive_selected_directory_aliases(self):
        alias = self.root / "недоступно"
        for target in ("missing", alias.name):
            alias.symlink_to(target)
            self.assertEqual(self.cli("--studio", alias).returncode, 2)
            alias.unlink()

    def test_outside_sections_and_compression_note(self):
        data = bytearray(tiny_elf(b"arbitrary"))
        struct.pack_into(">I", data, 52 + 2 * 40 + 8, 0x800)
        offset = 1024 * 1024 - 2
        data.extend(bytes(offset - len(data)) + b"/home/secret")
        groups, notes = paths.inspect(data, ())
        self.assertIn("compressed_sections_raw_only", notes)
        self.assertEqual(groups[0]["section"], "unmapped")
        self.assertEqual(groups[0]["offsets"], [offset])

    def test_bad_metadata_keeps_raw_matches(self):
        broken = bytearray(tiny_elf(b"/Users/private"))
        struct.pack_into(">I", broken, 52 + 2 * 40 + 16, 0xffffffff)
        for data in (b"\x7fELF/home/private", broken):
            self.out.write_bytes(data)
            result = paths.report(self.out)
            self.assertEqual(result["status"], 2)
            self.assertEqual(result["files"][0]["notes"], ["invalid_elf"])
            self.assertEqual(result["rule_counts"], dict(home_reference=1))

    def test_sectionless_and_warning(self):
        data = bytearray(tiny_elf(b"/usr/share/calf/sf2"))
        data[32:36] = bytes(4)
        data[48:52] = bytes(4)
        self.out.write_bytes(data)
        result = paths.report(self.out)
        self.assertEqual(result["files"][0]["notes"], ["no_section_table"])
        self.assertEqual(result["cause_counts"], dict(unclassified=1))
        self.assertEqual(result["rule_counts"], dict(embedded_system_path=1))
        self.assertEqual(result["status"], 0)

    def test_no_elf(self):
        self.assertEqual(self.cli(self.root).returncode, 2)
        self.assertEqual(self.cli(self.root, "--prefix", "relative").returncode, 2)


if __name__ == "__main__":
    unittest.main()
