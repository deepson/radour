#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic archive checks plus opt-in Preview 51 installation and corruption tests."""
import argparse
import hashlib
import io
import lzma
import os
from pathlib import Path
import re
import struct
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import accept
sys.path.pop(0)

R = accept.ROOT
DIR, FILE, LINK = tarfile.DIRTYPE, tarfile.REGTYPE, tarfile.SYMTYPE
BASE = [(R, DIR, ''), (R + '/SHA256SUMS', FILE, b'sample')]
INSTALL = None


def archive(*extra):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode='w') as tar:
        for name, kind, value, *mode in BASE + list(extra):
            item = tarfile.TarInfo(name)
            item.type = kind
            item.mode = mode[0] if mode else {DIR: 0o755, LINK: 0o777}.get(kind, 0o644)
            if kind == FILE:
                item.size = len(value)
                tar.addfile(item, io.BytesIO(value))
            else:
                item.linkname = value
                tar.addfile(item)
    return raw.getvalue()


def elf(name, version, *, consumer=False, editor_tag=None):
    """Tiny ELF section fixture without executable segments."""
    head = bytearray(64)
    head[:7] = b'\x7fELF\x02\x01\x01'
    struct.pack_into('<HH', head, 16, 3, 62)
    struct.pack_into('<Q', head, 40, 64)
    struct.pack_into('<HH', head, 58, 64, 4)
    strings = b'\0' + name.encode() + b'\0' + version.encode() + b'\0'
    dynamic = struct.pack('<QQQQ', 14, 1, 0, 0)
    definition = struct.pack('<HHHHIIIII', 1, 0, 1, 1, 0, 20, 0, len(name) + 2, 0)
    kind = 0x6ffffffd
    if consumer:
        kind = 0x6ffffffe
        dynamic = struct.pack('<QQQQ', 1, 1, 0, 0)
        definition = struct.pack('<HHIII', 1, 1, 1, 16, 0) + struct.pack('<IHHII', 0, 0, 1, len(name) + 2, 0)
    if editor_tag is not None:
        second = list(accept.EQ_PRIVATE)[1]
        dynamic = dynamic[:-16] + struct.pack('<QQ', 1, len(strings))
        strings += second.encode() + bytes(1)
        dynamic += struct.pack('<QQQQ', editor_tag, len(strings), 0, 0)
        strings += b'$ORIGIN/private' + bytes(1)
    tables = [bytes(64)]
    position = 64 * 5
    for kind, body in ((3, strings), (6, dynamic), (kind, definition)):
        tables.append(struct.pack('<IIQQQQIIQQ', 0, kind, 0, 0, position, len(body), 1, 0, 0, 0))
        position += len(body)
    return bytes(head) + b''.join(tables) + strings + dynamic + definition


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir='/tmp')
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.path = self.work / 'sample.tar.xz'
        self.sidecar = self.path.with_name(self.path.name + '.sha256')

    def seal(self, data):
        self.path.write_bytes(data)
        digest = hashlib.sha256(data).hexdigest()
        self.sidecar.write_text(f'{digest}  {self.path.name}\n')
        return digest

    def test_roundtrip(self):
        data = archive((R + '/bin', DIR, ''), (R + '/файл 1', FILE, b'hello', 0o755),
                       (R + '/bin/name', LINK, '../файл 1'), (R + '/bin/alias', LINK, 'name'))
        expected = self.seal(lzma.compress(data))
        root = accept.snapshot(self.path, self.work, expected)
        self.assertIn('Проверка установки 51', str(root))
        self.assertEqual((root / 'bin/alias').read_bytes(), b'hello')
        self.assertEqual((root / 'файл 1').stat().st_mode & 0o777, 0o755)

    def test_tar_end_across_record_boundary(self):
        for blocks in range(20):
            content = b'A' * (blocks * tarfile.BLOCKSIZE)
            data = archive((R + '/sample', FILE, content))
            with self.subTest(blocks=blocks):
                dest = self.work / f'case-{blocks}'
                root = accept.extract(io.BytesIO(data), dest)
                self.assertEqual((root / 'sample').read_bytes(), content)
                for bad in (data[:-512], data + bytes(512), data[:-1] + b'x'):
                    with self.assertRaisesRegex(ValueError, 'tar_trailer'):
                        accept.extract(io.BytesIO(bad), self.work / 'bad')
                    self.assertFalse((self.work / 'bad').exists())

    def test_sidecar_and_digest(self):
        expected = self.seal(b'first')
        self.path.write_bytes(b'other')
        with self.assertRaisesRegex(ValueError, 'archive_digest'):
            accept.snapshot(self.path, self.work, expected)
        self.seal(b'other')
        with self.assertRaisesRegex(ValueError, 'sidecar_mismatch'):
            accept.snapshot(self.path, self.work, expected)

    def test_nonregular_inputs(self):
        expected = self.seal(b'sample')
        self.path.rename(self.work / 'original')
        self.path.symlink_to('original')
        with self.assertRaises(OSError):
            accept.snapshot(self.path, self.work, expected)
        self.path.unlink()
        os.mkfifo(self.path)
        with self.assertRaisesRegex(ValueError, 'invalid_input'):
            accept.snapshot(self.path, self.work, expected)
        self.sidecar.rename(self.work / 'side')
        self.sidecar.symlink_to('side')
        with self.assertRaises(OSError):
            accept.snapshot(self.path, self.work, expected)

    def test_xz_boundaries(self):
        valid = lzma.compress(archive())
        for data, reason in ((valid[:-1], 'truncated_xz'), (valid + valid, 'extra_xz_data'),
                             (valid + b'trailer', 'extra_xz_data')):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                accept.snapshot(self.path, self.work, self.seal(data))
        with self.assertRaisesRegex(ValueError, 'expanded_limit'):
            accept.unpack_xz(io.BytesIO(valid), io.BytesIO(), limit=100)

    def test_malformed_tree(self):
        cases = [
            ('external_path', ('/outside', FILE, b'')),
            ('external_path', (R + '/../outside', FILE, b'')),
            ('external_path', ('other/root', FILE, b'')),
            ('invalid_path', (R + '/back\\slash', FILE, b'')),
            ('duplicate_or_limit', (R + '/SHA256SUMS', FILE, b'bad')),
            ('type_or_mode', (R + '/fifo', tarfile.FIFOTYPE, '')),
            ('type_or_mode', (R + '/hardlink', tarfile.LNKTYPE, R + '/SHA256SUMS')),
            ('type_or_mode', (R + '/special', FILE, b'', 0o4755)),
            ('external_link', (R + '/alias', LINK, '../other')),
            ('invalid_link', (R + '/alias', LINK, '/etc/hosts')),
            ('dangling_or_cyclic', (R + '/alias', LINK, 'missing')),
            ('dangling_or_cyclic', (R + '/a', LINK, 'b'), (R + '/b', LINK, 'a')),
            ('invalid_parent', (R + '/a', LINK, 'SHA256SUMS'), (R + '/a/b', FILE, b'bad')),
        ]
        for error, *entries in cases:
            with self.subTest(entries=entries), self.assertRaisesRegex(ValueError, error):
                accept.extract(io.BytesIO(archive(*entries)), self.work / 'extract')
            self.assertEqual(list(self.work.iterdir()), [])

    def test_link_depth(self):
        many = [(R + '/' + str(i), LINK, str(i + 1)) for i in range(40)]
        many.append((R + '/40', LINK, 'SHA256SUMS'))
        with self.assertRaisesRegex(ValueError, 'dangling_or_cyclic'):
            accept.extract(io.BytesIO(archive(*many)), self.work / 'extract')

    def test_hidden_trailer(self):
        with self.assertRaisesRegex(ValueError, 'tar_trailer'):
            accept.extract(io.BytesIO(archive() + archive()), self.work / 'extract')

    def test_editor_scope(self):
        audit = SimpleNamespace(SONAME=re.compile(r'lib.*'), DEPS='deps', LIB='lib/')
        studio = SimpleNamespace(contents={'deps': b''}, files={}, needed={})

        def inspect():
            return accept.closure(self.work, audit, studio, {'components': {}}, {'bundles': {}}, [])

        first, second = accept.EQ_PRIVATE
        (self.work / accept.EQ_GUI / 'private').mkdir(parents=True)
        client = self.work / accept.EQ_ENTRY
        studio.needed[accept.EQ_ENTRY] = {first, second}
        client.write_bytes(elf(first, 'V1', consumer=True, editor_tag=15))
        with self.assertRaisesRegex(ValueError, 'missing_eq10q_private_library'):
            inspect()
        for name, path in accept.EQ_PRIVATE.items():
            (self.work / path).write_bytes(elf(name, 'V1'))
            studio.needed[path] = set()
        self.assertEqual(inspect()['missing'], [])
        self.assertEqual(inspect()['missing_versions'], {})
        client.write_bytes(elf(first, 'V1', consumer=True, editor_tag=29))
        with self.assertRaisesRegex(ValueError, 'unexpected_eq10q_rpath'):
            inspect()
        client.write_bytes(elf(first, 'V2', consumer=True, editor_tag=15))
        self.assertEqual(inspect()['missing_versions'], {accept.EQ_PRIVATE[first]: ['V2']})
        (self.work / accept.EQ_PRIVATE[first]).write_bytes(elf(second, 'V2'))
        with self.assertRaisesRegex(ValueError, 'unexpected_eq10q_provider'):
            inspect()
        (self.work / accept.EQ_PRIVATE[first]).write_bytes(elf(first, 'V2'))
        (self.work / 'unrelated').write_bytes(elf(first, 'V2', consumer=True))
        studio.needed['unrelated'] = {first}
        self.assertEqual(inspect()['missing'], [first])
        self.assertEqual(inspect()['missing_versions'], {first: ['V2']})

    def test_provider_versions(self):
        lib = 'libtest.so.4'
        audit = SimpleNamespace(SONAME=re.compile(r'libtest\.so\.4'), DEPS='deps', LIB='lib/')
        studio = SimpleNamespace(contents={'deps': b'a\nb\nc\nlibtest.so.4\n'}, files={}, needed={})

        def inspect():
            return accept.closure(self.work, audit, studio, {'components': {}}, {'bundles': {}}, [self.work])

        self.assertIn(lib, inspect()['missing'])
        target = self.work / lib
        target.write_bytes(elf('libtest.so.3', 'V1'))
        with self.assertRaisesRegex(ValueError, 'wrong_provider_soname'):
            inspect()
        target.write_bytes(elf(lib, 'V1'))
        self.assertEqual(inspect()['host_elf'], 1)
        self.assertEqual(accept.elf_metadata(io.BytesIO(target.read_bytes()))[2], {'V1'})
        (self.work / 'client').write_bytes(elf(lib, 'V2', consumer=True))
        studio.needed['client'] = {lib}
        self.assertEqual(inspect()['missing_versions'], {lib: ['V2']})
        target.write_bytes(elf(lib, 'V2'))
        self.assertEqual(inspect()['missing_versions'], {})
        target.write_bytes(bytes(64))
        with self.assertRaisesRegex(ValueError, 'wrong_elf_arch'):
            inspect()


class Preview51(unittest.TestCase):
    def test_install_then_corrupt(self):
        if INSTALL is None:
            self.skipTest('pass --archive and --tools for the real installation')
        audit = accept.helper(INSTALL.tools / 'audit.py')
        paths = accept.helper(INSTALL.tools / 'path_report.py')
        with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
            root = accept.snapshot(INSTALL.archive, Path(tmp), accept.SHA)
            result = accept.inspect(root, audit, paths)
            self.assertTrue(result['local'], result)
            self.assertFalse(result['redistributable'])
            self.assertEqual(result['entries'], {'file': 4034, 'link': 48, 'directory': 149})
            self.assertEqual(result['stats']['files'], 4081)
            self.assertEqual(result['dependencies']['studio_elf'], 150)
            self.assertFalse(result['dependencies']['missing_versions'])
            # Corrupt only our own extracted copies. No second access to the input archive.
            alias = root / 'bin/ardour9'
            alias.unlink()
            alias.symlink_to('ardour9-lua')
            bad_link = accept.inspect(root, audit, paths)
            self.assertFalse(bad_link['local'])
            self.assertLessEqual({'link_manifest_mismatch', 'wrong_start_target'},
                                 {item['code'] for item in bad_link['findings']})
            alias.unlink()
            alias.symlink_to('../start.sh')
            (root / 'start.sh').chmod(0o644)
            (root / 'COPYING').unlink()
            (root / 'bin/unlisted').write_bytes(b'extra')
            (root / (audit.RINFO + '.sha256')).write_bytes(b'wrong')
            (root / 'runtime/yabridge/yabridgectl').write_bytes(b'changed')
            manifest = root / audit.SUMS
            manifest.write_bytes(b'0' * 64 + manifest.read_bytes()[64:])
            broken = accept.inspect(root, audit, paths)
            self.assertFalse(broken['local'])
            codes = {item['code'] for item in broken['findings']}
            self.assertLessEqual({'not_in_manifest', 'missing_or_excluded_manifest_entries', 'checksum_mismatch',
                                  'invalid_launcher', 'unexpected_manifest_digest',
                                  'runtime_manifest_hash'}, codes)
        self.assertFalse(root.exists())


if __name__ == '__main__':
    sys.addaudithook(accept.offline)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path)
    parser.add_argument('--tools', type=Path, default=Path(__file__).resolve().parents[1])
    options = parser.parse_args()
    if options.archive:
        INSTALL = options
    unittest.main(argv=[__file__], verbosity=2)
