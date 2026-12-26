#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux x86_64. Replay Studio upgrades without starting any helper or host."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import importlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from xml.etree import ElementTree as ET


def sandbox(event, args):
    if event.startswith(('subprocess.', 'socket.')) or event in (
            'os.exec', 'os.posix_spawn', 'os.system', 'os.fork', 'os.forkpty', 'os.spawn'):
        raise AssertionError('No external programs or network in this test: ' + event)


def tree(root):
    return {str(p.relative_to(root)): p.readlink() if p.is_symlink() else p.read_bytes() if p.is_file() else None
            for p in root.rglob('*')}


def stamp(info):
    # Synthetic metadata model of Linux lab_vst_cache.h, not a plugin scan.
    return '/'.join(map(str, (info.st_dev, info.st_ino, info.st_size,
                              *divmod(info.st_mtime_ns, 10**9), *divmod(info.st_ctime_ns, 10**9))))


def indices(cache, revision, seed=False):
    """The two exact centralized layouts emitted by mock_controller, 64-bit peers only."""
    found = {}
    for kind, wrapper, link, suffix in (
        ('vst2', 'Keys.so', 'Keys.dll', '-x64.v2i'),
        ('vst3', 'Pad.vst3/Contents/x86_64-linux/Pad.so',
         'Pad.vst3/Contents/x86_64-win/Pad.vst3', '.v3i'),
    ):
        folder = Path(revision['scan'][kind])
        module, peer = folder / wrapper, folder / link
        key = hashlib.sha1(os.fsencode(module)).hexdigest() + suffix
        dest = cache / 'dawlab9/vst' / key
        meta = {'dawlab-module-stat': stamp(module.stat()),
                'dawlab-windows-stat': stamp(peer.lstat()) + ':' + stamp(peer.stat())}
        if seed:
            dest.parent.mkdir(parents=True, exist_ok=True)
            ET.ElementTree(ET.Element(kind.upper() + 'Cache', meta)).write(dest)
        if not dest.exists():
            found[kind] = 'missing'
        elif ET.parse(dest).getroot().attrib != meta:
            found[kind] = 'changed'
        else:
            found[kind] = 'same'
    return found


class Transfer(Exception):
    """Stop at execve. Only the launcher's own second validation is replayed."""


def intercept(binary, argv, env):
    raise Transfer(binary, argv, dict(env))


class ProfileUpgrade(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix='profile-upgrade-', dir='/tmp')
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.a, self.b = self.base / 'Studio A', self.base / 'Студия Б'
        self.data, self.cache = self.base / 'Data', self.base / 'Cache'
        self.prefix = self.data / 'dawlab9/windows/default/pfx'
        self.env = dict(HOME=str(self.base / 'Home'), XDG_CONFIG_HOME=str(self.base / 'Config'),
                        XDG_DATA_HOME=str(self.data), XDG_CACHE_HOME=str(self.cache), PATH='/empty')
        self.enterContext(patch.dict(os.environ, self.env, clear=True))
        self.enterContext(patch.object(os, 'execve', new=intercept))
        self.enterContext(patch.object(subprocess, 'Popen', side_effect=AssertionError('unexpected process')))
        self.enterContext(patch.object(subprocess, 'run', side_effect=self.dispatch))
        self.enterContext(patch.object(vst, 'run', side_effect=fixture.mock_controller))
        # Non-loadable ELF headers. No program segment, shell body or Windows code.
        elf = bytearray(120)
        elf[:6] = b'\x7fELF\x02\x01'
        struct.pack_into('<HH', elf, 16, 3, 62)
        struct.pack_into('<Q', elf, 32, 64)
        struct.pack_into('<HHH', elf, 52, 64, 56, 1)
        for file in ('bin/wine', 'bin/wineserver', 'lib/wine/x86_64-unix/ntdll.so'):
            fixture.put(self.a / 'runtime/wine' / file, elf + file.encode(), True)
        bridge = self.a / 'runtime/yabridge'
        for file in (*vst.LIBS, 'yabridgectl', 'yabridge-host.exe.so'):
            fixture.put(bridge / file, elf + file.encode(), True)
        fixture.put(bridge / 'yabridge-host.exe', b'#!marker\n# WINELOADER\n', True)
        for name in ('start.sh', 'lib/ardour9/dawlab-windows-vst', 'lib/ardour9/dawlab-launch-windows',
                     'lib/ardour9/dawlab-remember-windows', 'lib/ardour9/dawlab-scan-windows'):
            fixture.put(self.a / name, b'marker', True)
        fixture.put(self.a / 'share/dawlab/runtime.json', b'{"schema":1,"components":{}}')
        shutil.copytree(self.a, self.b)
        fixture.mock_prefix(self.prefix)
        for file in ('VstPlugins/Keys.dll', 'VST3/Pad.vst3'):
            fixture.put(self.prefix / 'drive_c' / file, fixture.pe())

    def call(self, module, root, argv, env):
        out, err = io.StringIO(), io.StringIO()
        path = root / 'lib/ardour9' / self.names[module]
        with patch.object(module, '__file__', str(path)), patch.dict(os.environ, env, clear=True), \
                redirect_stdout(out), redirect_stderr(err):
            code = module.main(list(map(str, argv)))
        return subprocess.CompletedProcess(argv, code, out.getvalue().encode(), err.getvalue().encode())

    def dispatch(self, command, *, cwd, env, **kwargs):
        # Resolve only known calls. No command, including an unexpected one, reaches Popen.
        root = Path(cwd)
        self.assertIn(root, (self.a, self.b))
        for module, modes in ((vst, ('status', 'sync')), (launch, ('--wine',))):
            if Path(command[0]) == root / 'lib/ardour9' / self.names[module]:
                self.assertIn(command[1], modes)
                return self.call(module, root, command[1:], env)
        self.fail(command)

    def cli(self, module, root, *argv, ok=True):
        proc = self.call(module, root, argv, self.env)
        self.assertEqual(proc.returncode, 0 if ok else 1, (proc.stdout, proc.stderr))
        result = json.loads(proc.stdout)
        self.assertIs(result['ok'], ok)
        return result

    def remember(self, root, rev):
        reply = self.cli(remember, root, '--remember', '--wine', rev['wine'], '--prefix', self.prefix,
                         '--confirm-sha256', rev['sha256'])
        self.assertTrue(reply['valid'])

    def boot(self, root, *, enabled):
        with self.assertRaises(Transfer) as action:
            self.call(remember, root, ['--resume'], self.env)
        binary, argv, env = action.exception.args
        if enabled:
            self.assertEqual(Path(binary), root / 'lib/ardour9/dawlab-launch-windows')
            self.assertIn('--resume-confirmed', argv)
            with self.assertRaises(Transfer) as action:
                self.call(launch, root, argv[1:], env)
            binary, argv, env = action.exception.args
        self.assertEqual(Path(binary), root / 'start.sh')
        if enabled:
            self.assertEqual(env['WINEPREFIX'], str(self.prefix))
            self.assertEqual(env['DAWLAB_YABRIDGE_LIBDIR'], str(root / 'runtime/yabridge'))
            self.assertNotIn(remember.SKIP, env)
        else:
            self.assertEqual(env, {**self.env, remember.SKIP: '1'})
        return env

    def seed(self, managed=True):
        if managed:
            loader = (self.a / 'runtime/wine/bin/wine').resolve(strict=True)
            vst.write_new(self.prefix / vst.MARKER, dict(prefix=str(self.prefix), dlls={}, wine=str(loader)))
        rev = self.cli(scan, self.a, '--sync')
        self.assertEqual(rev['plugins'], 2)
        self.remember(self.a, rev)
        self.boot(self.a, enabled=True)
        self.assertEqual(indices(self.cache, rev, seed=True), dict(vst2='same', vst3='same'))
        return rev

    def test_move_managed(self):
        old = self.seed()
        before = tree(self.base)
        new = self.cli(scan, self.b)
        self.assertNotEqual(old['active_file'], new['active_file'])
        if self.patched:
            self.assertIn('переноса', new['warning'])
        self.assertEqual((new['candidates'], new['profile']), (2, None))
        self.assertFalse(self.cli(remember, self.b, '--status')['remembered'])
        self.boot(self.b, enabled=False)
        self.cli(launch, self.b, '--dry-run', ok=False)
        self.assertEqual(before, tree(self.base))
        failure = self.cli(scan, self.b, '--sync', ok=False)
        self.assertIn(old['wine'], failure['error'])
        self.assertFalse(Path(new['active_file']).exists())
        self.assertEqual((self.prefix / vst.MARKER).read_bytes(),
                         before[str(self.prefix.relative_to(self.base) / vst.MARKER)])
        self.boot(self.a, enabled=True)
        # Explicitly choosing the original Wine works only while that runtime still exists.
        pinned = self.cli(scan, self.b, '--sync', '--wine', old['wine'])
        self.assertNotIn(pinned['active_file'], (old['active_file'], new['active_file']))
        self.remember(self.b, pinned)
        self.assertEqual(self.boot(self.b, enabled=True)['WINELOADER'], old['wine'])
        self.a.rename(self.base / 'retired')
        self.boot(self.b, enabled=False)
        self.cli(scan, self.b, '--sync', ok=False)

    def test_wine_alias_retargeted(self):
        wine = self.a / 'runtime/wine/bin/wine'
        first = wine.rename(wine.with_name('wine64-a'))
        wine.symlink_to(first.name)
        rev = self.seed()
        self.assertEqual(self.boot(self.a, enabled=True)['WINELOADER'], str(first))
        other = first.with_name('wine64-b')
        shutil.copyfile(first, other)
        other.chmod(0o700)
        wine.unlink()
        wine.symlink_to(other.name)
        # Pointer hashes the requested name. The manifest and marker pin the resolved one.
        self.assertEqual(self.cli(scan, self.a, ok=False)['active_file'], rev['active_file'])
        self.boot(self.a, enabled=False)
        self.cli(scan, self.a, '--sync', ok=False)
        fresh = self.cli(scan, self.a, '--sync', '--wine', first)
        self.assertNotEqual(fresh['active_file'], rev['active_file'])

    def test_move_external_prefix(self):
        old = self.seed(managed=False)
        profile = Path(old['profile'])
        before, cache, prefix = tree(profile), tree(self.cache), tree(self.prefix)
        self.a.rename(self.base / 'retired')
        links = list((profile / 'data/yabridge').iterdir())
        self.assertEqual(len(links), 6)
        self.assertTrue(all(p.is_symlink() and p.readlink().parent == self.a / 'runtime/yabridge'
                            and not p.exists() for p in links))
        self.assertTrue(Path(old['scan']['vst2'], 'Keys.dll').exists())
        new = self.cli(scan, self.b, '--sync')
        self.assertNotEqual(old['active_file'], new['active_file'])
        self.assertNotEqual(old['profile'], new['profile'])
        self.assertEqual(indices(self.cache, new), dict(vst2='missing', vst3='missing'))
        self.assertEqual(indices(self.cache, old), dict(vst2='same', vst3='same'))
        self.boot(self.b, enabled=False)
        self.remember(self.b, new)
        self.assertEqual(self.boot(self.b, enabled=True)['WINELOADER'], new['wine'])
        self.assertEqual((tree(profile), tree(self.cache), tree(self.prefix)), (before, cache, prefix))

    def test_in_place(self):
        rev = self.seed()
        profile = Path(rev['profile'])
        self.a.rename(self.base / 'retired')
        shutil.copytree(self.b, self.a)  # byte-identical unpack, different inodes
        self.boot(self.a, enabled=True)
        before = tree(self.base)
        for file in ('wine/bin/wine', 'wine/bin/wineserver', 'wine/lib/wine/x86_64-unix/ntdll.so',
                     'yabridge/yabridge-host.exe', 'yabridge/yabridge-host.exe.so',
                     'yabridge/libyabridge-vst2.so', 'yabridge/libyabridge-vst3.so',
                     'yabridge/libyabridge-chainloader-vst2.so', 'yabridge/libyabridge-chainloader-vst3.so'):
            with self.subTest(file=file):
                path = self.a / 'runtime' / file
                saved = path.read_bytes()
                try:
                    path.write_bytes(saved + b'update')
                    # The discovery preview validates routes, not runtime bytes.
                    self.assertEqual(self.cli(scan, self.a)['sha256'], rev['sha256'])
                    allowed = not self.patched and 'chainloader' not in file
                    result = self.cli(launch, self.a, '--dry-run', ok=allowed)
                    if allowed:
                        self.assertEqual(result['sha256'], rev['sha256'])
                    self.boot(self.a, enabled=allowed)
                    self.assertEqual(indices(self.cache, rev), dict(vst2='same', vst3='same'))
                finally:
                    path.write_bytes(saved)
        self.assertEqual(tree(self.base), before)
        self.assertEqual(vst.digest(profile / 'profile.json'), rev['sha256'])

    def test_package_inventory(self):
        old = self.seed()
        inventory = self.a / 'share/dawlab/runtime.json'
        data = inventory.read_bytes()
        inventory.write_bytes(b'{"schema":1,"components":{"wine":"new"}}')
        self.boot(self.a, enabled=not self.patched)
        inventory.unlink()
        self.boot(self.a, enabled=not self.patched)
        inventory.write_bytes(data)
        self.boot(self.a, enabled=True)
        self.assertEqual(indices(self.cache, old), dict(vst2='same', vst3='same'))

    def test_resync_and_confirmation(self):
        old = self.seed()
        loader = self.a / 'runtime/yabridge/libyabridge-chainloader-vst2.so'
        loader.write_bytes(loader.read_bytes() + b'update')
        self.boot(self.a, enabled=False)
        self.assertEqual(self.cli(scan, self.a)['profile'], old['profile'])
        cache = tree(self.cache)
        fresh = self.cli(scan, self.a, '--sync')
        self.assertEqual(old['active_file'], fresh['active_file'])
        self.assertNotEqual(old['sha256'], fresh['sha256'])
        self.assertEqual(indices(self.cache, fresh), dict(vst2='missing', vst3='missing'))
        self.assertEqual(tree(self.cache), cache)
        self.cli(launch, self.a, '--launch', '--confirm-sha256', old['sha256'], ok=False)
        self.boot(self.a, enabled=False)
        self.remember(self.a, fresh)
        self.boot(self.a, enabled=True)

    def test_relocated_pointer_rejected(self):
        old = self.seed()
        pointer = Path(self.cli(scan, self.b)['active_file'])
        pointer.parent.mkdir(mode=0o700)
        shutil.copyfile(old['active_file'], pointer)
        self.cli(scan, self.b, ok=False)
        self.cli(launch, self.b, '--dry-run', ok=False)
        self.boot(self.a, enabled=True)

    def test_legacy_manifest(self):
        old = self.seed()
        pointer = Path(old['active_file'])
        profile = Path(old['profile']) / 'profile.json'
        info = json.loads(profile.read_bytes())
        pins = info.pop('runtime_files_sha256', None)
        self.assertEqual(pins is not None, self.patched)
        # Reproduce pre-upgrade data without relying on a checksum mismatch.
        profile.write_text(json.dumps(info))
        record = json.loads(pointer.read_bytes())
        record['sha256'] = vst.digest(profile)
        pointer.write_text(json.dumps(record))
        saved, = (self.base / 'Config/dawlab9').glob('windows-resume-*.json')
        details = json.loads(saved.read_bytes())
        details['sha256'] = record['sha256']
        saved.write_text(json.dumps(details))
        self.assertEqual(self.cli(scan, self.a)['sha256'], record['sha256'])
        self.cli(launch, self.a, '--dry-run', ok=not self.patched)
        self.boot(self.a, enabled=not self.patched)
        fresh = self.cli(scan, self.a, '--sync')
        self.remember(self.a, fresh)
        self.boot(self.a, enabled=True)

    def test_update_during_sync(self):
        old = self.seed()
        pointer = Path(old['active_file'])
        saved = pointer.read_bytes()
        host = self.a / 'runtime/yabridge/yabridge-host.exe.so'
        original = host.read_bytes()

        def during_sync(command, env, cwd):
            result = fixture.mock_controller(command, env, cwd)
            if command[1] == 'sync':
                host.write_bytes(original + b'update')
            return result

        with patch.object(vst, 'run', side_effect=during_sync):
            reply = self.cli(scan, self.a, '--sync', ok=not self.patched)
        self.assertEqual(reply['activated'], not self.patched)
        self.assertEqual(pointer.read_bytes() == saved, self.patched)
        host.write_bytes(original)
        self.boot(self.a, enabled=self.patched)

    def test_missing_bridge_link(self):
        rev = self.seed()
        link = Path(rev['profile']) / 'data/yabridge/yabridge-host.exe'
        link.unlink()
        preview = self.cli(scan, self.a)
        self.assertEqual(preview['profile'], rev['profile'])
        if self.patched:
            self.assertIn('обёрток', preview['warning'])
        self.cli(launch, self.a, '--dry-run', ok=False)
        self.boot(self.a, enabled=False)

    def test_peer_replaced(self):
        rev = self.seed()
        target = self.prefix / 'drive_c/VstPlugins/Keys.dll'
        target.write_bytes(fixture.pe() + b'changed DLL')
        self.assertEqual(indices(self.cache, rev), dict(vst2='changed', vst3='same'))
        self.boot(self.a, enabled=True)


def setUpModule():
    global scan, vst, launch, remember, fixture
    tools = options.tools.resolve(strict=True) if __name__ == '__main__' else Path(__file__).resolve().parent
    if __name__ != '__main__' and not (tools / 'scan_windows.py').is_file():
        raise unittest.SkipTest('Use --tools with an integrated copy of the Studio utilities')
    sys.path.insert(0, str(tools))
    unittest.addModuleCleanup(sys.path.remove, str(tools))
    scan, vst, launch, remember, fixture = (importlib.import_module(name) for name in
        ('scan_windows', 'windows_vst', 'launch_windows', 'remember_windows', 'test_launch_windows'))
    ProfileUpgrade.names = {scan: 'dawlab-scan-windows', vst: 'dawlab-windows-vst',
                            launch: 'dawlab-launch-windows', remember: 'dawlab-remember-windows'}
    ProfileUpgrade.patched = not options.baseline if __name__ == '__main__' else True


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tools', type=Path, default=Path(__file__).resolve().parent,
                        help='trusted integrated tools/lab/distribution')
    behavior = parser.add_mutually_exclusive_group()
    behavior.add_argument('--patched', action='store_true', help='require pinned runtime identity (default)')
    behavior.add_argument('--baseline', action='store_true', help='only for a pre-pinning reference tree')
    options = parser.parse_args()
    sys.addaudithook(sandbox)
    unittest.main(argv=[__file__], verbosity=2)
