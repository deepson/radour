#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the environment overlay with local compilers, without running any test ELF."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest

import build_env
import path_report


class BuildEnvTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.physical = self.root / "home/home/Проект"
        self.physical.mkdir(parents=True)
        self.source = self.root / "вход 'с пробелами' $200"
        self.source.symlink_to(self.physical)
        self.cargo = self.source / "локальный Cargo"
        self.env = dict(PATH="/usr/bin:/bin", HOME=str(self.root), TMPDIR=str(self.root),
                        LC_ALL="C.UTF-8", CARGO_HOME=str(self.cargo))

    def cli(self, *args):
        return subprocess.run([sys.executable, "-B", build_env.__file__, "--source", self.source, *args],
                              env=self.env, cwd=self.root, text=True, capture_output=True)

    def test_overlay_preserves_flags_and_does_not_mutate_input(self):
        self.env.update(CFLAGS="-O2 '-DVALUE=one two'", CXXFLAGS="-std=c++17",
                        RUSTFLAGS="-C debuginfo=1", PRIVATE_TOKEN="not-for-output")
        before = self.env.copy()
        changes = build_env.overlay(self.source, self.env)
        self.assertEqual(self.env, before)
        self.assertEqual(changes["CARGO_NET_OFFLINE"], "true")
        self.assertEqual(changes["RECONFIGURE"], "1")
        self.assertNotIn("PRIVATE_TOKEN", changes)
        self.assertFalse(self.cargo.exists())
        self.assertFalse((self.source / "build").exists())
        self.assertEqual(shlex.split(changes["CFLAGS"])[:2], ["-O2", "-DVALUE=one two"])
        self.assertEqual(shlex.split(changes["CXXFLAGS"])[0], "-std=c++17")
        rust = changes["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertEqual(rust[:2], ["-C", "debuginfo=1"])
        for src in (self.source, self.physical):
            self.assertIn(f"--remap-path-prefix={src}=src", rust)
            self.assertIn(f"--remap-path-prefix={src}/build=build", rust)
            self.assertIn(f"--remap-path-prefix={src}/rust-daw/target=target", rust)
            self.assertIn(f"--remap-path-prefix={src}/локальный Cargo/registry/src=vendor", rust)
        self.assertEqual(build_env.overlay(self.source, self.env | changes), changes)
        result = self.cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), changes)
        self.assertIn("config_text.cc", result.stderr)
        self.assertNotIn("not-for-output", result.stdout)

    def test_shell_serialization_and_cargo_precedence(self):
        self.env.update(CARGO_ENCODED_RUSTFLAGS="--cfg\x1ftest_name=\"a b\"", RUSTFLAGS="inactive",
                        CFLAGS="'-DNAME=$(false)'")
        result = self.cli("--format", "sh")
        self.assertEqual(result.returncode, 0, result.stderr)
        changes = build_env.overlay(self.source, self.env)
        assignments = {}
        for line in result.stdout.rstrip("\n").split("\n"):
            command, assignment = shlex.split(line)
            self.assertEqual(command, "export")
            key, value = assignment.split("=", 1)
            assignments[key] = value
        self.assertEqual(assignments, changes)
        rust = changes["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertEqual(rust[:2], ["--cfg", 'test_name="a b"'])
        self.assertNotIn("inactive", rust)

    def test_explicit_external_roots(self):
        build = self.root / "сборка"
        target = self.root / "цель"
        cargo = self.root / "реестр"
        proc = self.cli("--build", build, "--target-dir", target, "--cargo-home", cargo)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        changes = json.loads(proc.stdout)
        self.assertEqual(changes["CARGO_TARGET_DIR"], str(target))
        self.assertEqual(changes["CARGO_HOME"], str(cargo))
        for var in ("CFLAGS", "CXXFLAGS"):
            flags = shlex.split(changes[var])
            self.assertIn(f"-ffile-prefix-map={build}=build", flags)
            self.assertIn(f"-ffile-prefix-map={target}=target", flags)
            self.assertIn(f"-ffile-prefix-map={cargo}/git/checkouts=git", flags)

    def test_invalid_or_ambiguous_mappings(self):
        for args in (("--build", self.physical), ("--build", "/"), ("--build", "bad=map"),
                     ("--target-dir", "split\x1fargument")):
            with self.subTest(args=args):
                self.assertEqual(self.cli(*args).returncode, 2)
        del self.env["CARGO_HOME"]
        self.assertEqual(self.cli().returncode, 2)

    def test_gcc_clang_logical_source_and_physical_cwd(self):
        changes = build_env.overlay(self.source, self.env)
        build = self.source / "build"
        build.mkdir()
        for cc, var in (("gcc", "CFLAGS"), ("g++", "CXXFLAGS"),
                        ("clang", "CFLAGS"), ("clang++", "CXXFLAGS")):
            with self.subTest(cc=cc):
                source = build / ("test.cc" if var == "CXXFLAGS" else "test.c")
                source.write_text("const char *where = __FILE__; int main(void) {return !where;}\n")
                output = self.root / "test-elf"
                subprocess.run([cc, "-g", *shlex.split(changes[var]), source, "-o", output],
                               cwd=build, env=self.env | changes, check=True)
                self.assertIn(b"build/test.c", output.read_bytes())
                report = path_report.report(output, [os.fsencode(self.root)])
                self.assertEqual(report["rule_counts"], {}, report)


if __name__ == "__main__":
    unittest.main()
