#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests using only synthetic studios in temporary directories."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import archive


def sha(data):
    return hashlib.sha256(data).hexdigest()


class ArchiveTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.root = self.work / "Проверка комплекта 02"
        self.out = self.work / "Комплект 01.tar.xz"
        self.sidecar = Path(str(self.out) + ".sha256")
        self.sums = self.root / "SHA256SUMS"
        self.links = self.root / "share/dawlab/SYMLINKS.txt"
        self.launch = self.root / "start.sh"
        self.alias = self.root / "bin/ardour9"
        self.data = self.root / "share" / ("Длинное имя " * 8 + "1.txt")
        self.links.parent.mkdir(parents=True)
        self.alias.parent.mkdir()
        (self.root / "пустая папка").mkdir()
        self.launch.write_bytes(b"synthetic launcher\n")
        self.launch.chmod(0o751)
        self.alias.symlink_to("../start.sh")
        (self.root / "bin/студия").symlink_to("ardour9")
        self.data.write_bytes(bytes(range(256)) * 1500)
        os.link(self.data, self.root / "share/копия")
        self.refresh()

    def refresh(self):
        # Match Stage.finish_links and Stage.manifest for known safe fixtures.
        self.links.touch()
        files = sorted(self.root.rglob("*"))
        self.links.write_text("".join(
            f"{p.relative_to(self.root)} -> {os.readlink(p)}\n" for p in files if p.is_symlink()))
        self.sums.write_text("".join(
            f"{sha(p.read_bytes())}  {p.relative_to(self.root)}\n"
            for p in files if p != self.sums and p.is_file()))

    def cli(self, out):
        return subprocess.run([sys.executable, "-B", str(Path(archive.__file__).absolute()),
                               "--studio", str(self.root), "--out", str(out)],
                              cwd=self.work, text=True, capture_output=True)

    def rejected(self):
        with self.assertRaises((ValueError, OSError, EOFError, tarfile.TarError)):
            archive.build(self.root, self.out)
        self.assertFalse(os.path.lexists(self.out))
        self.assertFalse(os.path.lexists(self.sidecar))
        self.assertEqual(list(self.work.glob(".archive-*")), [])

    def test_cli_reproducibility_and_roundtrip(self):
        first = self.cli(self.out)
        self.assertEqual(first.returncode, 0, first.stderr)
        row = f"{sha(self.out.read_bytes())}  {self.out.name}\n"
        self.assertEqual(first.stdout, row)
        self.assertEqual(self.sidecar.read_text(), row)

        moved = self.work / "другой путь" / self.root.name
        moved.parent.mkdir()
        self.root.rename(moved)
        self.root = moved
        for p in [moved, *moved.rglob("*")]:
            os.utime(p, (1234567, 1234567), follow_symlinks=False)
        again = self.work / "second.tar.xz"
        second = self.cli(again)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(self.out.read_bytes(), again.read_bytes())

        dest = self.work / "unpacked"
        base = self.root.name
        with tarfile.open(self.out, "r:xz") as tar:
            for info in tar:
                self.assertEqual((info.uid, info.gid, info.mtime, info.uname, info.gname), (0, 0, 0, "", ""))
                self.assertEqual(Path(info.name).parts[0], base)
                self.assertNotIn("..", Path(info.name).parts)
            self.assertEqual(tar.getmember(f"{base}/start.sh").mode, 0o751)
            self.assertTrue(tar.getmember(f"{base}/bin/ardour9").issym())
            self.assertTrue(tar.getmember(f"{base}/share/копия").islnk())
            tar.extractall(dest, filter="data")
        tree = dest / base
        self.assertTrue((tree / "пустая папка").is_dir())
        self.assertEqual(os.readlink(tree / "bin/ardour9"), "../start.sh")
        self.assertEqual(os.readlink(tree / "bin/студия"), "ardour9")
        for line in (tree / "SHA256SUMS").read_text().splitlines():
            self.assertEqual(sha((tree / line[66:]).read_bytes()), line[:64])

    def test_existing_paths_and_inside_tree(self):
        self.out.write_bytes(b"keep")
        self.assertNotEqual(self.cli(self.out).returncode, 0)
        self.assertEqual(self.out.read_bytes(), b"keep")
        self.out.unlink()
        self.sidecar.symlink_to("absent")
        with self.assertRaises(FileExistsError):
            archive.build(self.root, self.out)
        self.assertTrue(self.sidecar.is_symlink())
        self.assertFalse(self.out.exists())
        alias = self.work / "alias"
        alias.symlink_to(self.root)
        for root, out in [(self.root, alias / "new"), (alias, self.work / "new")]:
            with self.assertRaises(ValueError):
                archive.build(root, out)
            self.assertFalse(out.exists())

    def test_concurrent_creation(self):
        link = os.link
        for name in (self.out, self.sidecar):
            def race(src, dst):
                if dst == name:
                    name.write_bytes(b"competitor")
                link(src, dst)
            with patch.object(archive.os, "link", race), self.assertRaises(FileExistsError):
                archive.build(self.root, self.out)
            self.assertEqual(name.read_bytes(), b"competitor")
            name.unlink()
            self.assertFalse(self.out.exists())
            self.assertFalse(self.sidecar.exists())

    def test_manifest_before_writing(self):
        original = self.sums.read_bytes()
        first = original.splitlines(keepends=True)[0]
        with patch.object(archive, "write_archive") as writer:
            for value in (b"", original[:-1], first + original, original[len(first):],
                          original + b"bad\n", original + first[:66] + b"../elsewhere\n",
                          original + first[:66] + b"/outside\n", original + first[:66] + b"missing\n"):
                self.sums.write_bytes(value)
                self.rejected()
            self.sums.write_bytes(original)
            self.data.write_bytes(b"changed")
            self.rejected()
            self.sums.unlink()
            self.rejected()
            self.sums.symlink_to("start.sh")
            self.rejected()
            writer.assert_not_called()

    def test_symlink_targets(self):
        for target in ("/outside", "../../outside", "missing", "../bin/студия",
                       "../bin", "C:\\outside", "../start.sh/../start.sh"):
            with self.subTest(target=target):
                self.alias.unlink()
                self.alias.symlink_to(target)
                self.rejected()

    def test_directory_link_and_ambiguous_parent(self):
        ref = self.root / "alias"
        ref.symlink_to("share/dawlab")
        self.refresh()
        archive.build(self.root, self.out)
        with tarfile.open(self.out, "r:xz") as tar:
            name = self.root.name + "/alias"
            self.assertTrue(tar.getmember(name).issym())
            self.assertFalse(any(p.startswith(name + "/") for p in tar.getnames()))
        self.alias.unlink()
        self.alias.symlink_to("../alias/../../start.sh")
        self.refresh()
        with self.assertRaisesRegex(ValueError, "Ambiguous link"):
            archive.build(self.root, self.work / "other.tar.xz")

    def test_changed_symlink_same_content(self):
        other = self.root / "same"
        other.write_bytes(self.launch.read_bytes())
        self.refresh()
        self.alias.unlink()
        self.alias.symlink_to("../same")
        with self.assertRaisesRegex(ValueError, "SYMLINKS.txt"):
            archive.build(self.root, self.out)

    def test_unsafe_names_and_fifo(self):
        for name in ("bad\nname", "a\\b", "C:abs"):
            bad = self.root / name
            bad.touch()
            self.rejected()
            bad.unlink()
        os.mkfifo(self.root / "pipe")
        self.rejected()

    def test_verify_actual_compressed_payload(self):
        write = archive.write_archive

        def substituted(file, root, base, entries):
            before = self.launch.read_bytes()
            self.launch.write_bytes(b"!" * len(before))
            write(file, root, base, entries)
            self.launch.write_bytes(before)

        with patch.object(archive, "write_archive", substituted), self.assertRaisesRegex(ValueError, "SHA256SUMS"):
            archive.build(self.root, self.out)
        self.assertFalse(self.out.exists())
        self.assertFalse(self.sidecar.exists())

    def test_truncated_xz(self):
        write = archive.write_archive

        def truncate(file, *args):
            write(file, *args)
            os.truncate(file, file.stat().st_size - 4)

        with patch.object(archive, "write_archive", truncate):
            self.rejected()

    def test_link_change_during_packaging(self):
        write = archive.write_archive

        def mutate(file, *args):
            write(file, *args)
            self.alias.unlink()
            self.alias.symlink_to("../../outside")

        with patch.object(archive, "write_archive", mutate):
            self.rejected()


if __name__ == "__main__":
    unittest.main()
