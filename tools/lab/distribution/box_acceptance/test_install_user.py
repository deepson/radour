#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Isolated installer tests. Supply --archives and --tools for real pinned builds."""
import argparse
import configparser
from contextlib import chdir
import os
from pathlib import Path
import shlex
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import install_user as app
sys.path.pop(0)

ARCHIVES = None
VERSIONS = (51, 53)
WITH_GIO = False
TOOLS = app.TOOLS


def archive(number):
    return f'DAW-Lab-Preview-{number}-linux-x86_64.tar.xz'


def folder(number):
    return f'DAW-Lab-Linux-{number}'


def snapshot(path, private, digest, name):
    assert digest == path.name and path.name == archive(name.split('-')[-1])
    root = private / name
    for target in (app.START, app.NEW, app.ICON, app.WIZARD):
        item = root / target
        item.parent.mkdir(parents=True, exist_ok=True)
        item.write_bytes(b'fixture')
        item.chmod(0o644 if target in (app.ICON, app.WIZARD) else 0o755)
    return root


def inspect(root, audit, paths, manifest, digest):
    assert (manifest, digest) == (root.name, archive(root.name.split('-')[-1]))
    return dict(local=True, redistributable=False)


class Sandbox(unittest.TestCase):
    def setUp(self):
        self.addCleanup(os.umask, os.umask(0o022))
        tmp = tempfile.TemporaryDirectory(prefix='Проверка меню ', dir='/tmp')
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.enterContext(chdir(self.home))
        self.data = self.home / 'Локальные данные'
        self.prefix = self.home / 'Программы (тест)' / 'Звук и речь'
        self.desktop = self.data / 'applications' / app.DESKTOP
        self.enterContext(mock.patch.dict(os.environ, {
            'HOME': str(self.home), 'XDG_DATA_HOME': str(self.data),
            'XDG_RUNTIME_DIR': str(self.home), 'XDG_CONFIG_HOME': str(self.home / 'etc'),
            'XDG_CACHE_HOME': str(self.home / 'cache'), 'GIO_USE_VFS': 'local',
            'GSETTINGS_BACKEND': 'memory', 'DBUS_SESSION_BUS_ADDRESS': 'disabled:',
        }, clear=True))
        self.checks = SimpleNamespace(ARCHIVES={archive(n): (folder(n), archive(n), folder(n))
                                                for n in (51, 53)}, snapshot=snapshot,
                                      inspect=inspect, helper=lambda path: path)

    def cli(self, *args):
        opts = app.arguments(['--prefix', str(self.prefix), '--tools', str(TOOLS), *map(str, args)])
        return app.run(opts, self.checks)

    def check_menu(self, active, previous=None):
        config = configparser.ConfigParser(interpolation=None, delimiters=('=',))
        config.optionxform = str
        config.read_string(self.desktop.read_text(encoding='utf-8'))
        main = config['Desktop Entry']
        action = config['Desktop Action NewProject']
        self.assertEqual(main['Type'], 'Application')
        self.assertEqual(main['Terminal'], 'false')
        self.assertEqual(main['Actions'], 'NewProject;')
        self.assertEqual(action['Name[ru]'], 'Новый проект')
        root = self.prefix / folder(active)
        for group, target in [(main, 'start.sh'), (action, 'bin/dawlab-new-project')]:
            self.assertEqual(shlex.split(group['Exec']), [str(root / target)])
            self.assertTrue(os.access(root / target, os.X_OK))
        self.assertEqual(main['Icon'], str(root / app.ICON))
        self.assertTrue((root / app.ICON).is_file())
        self.assertEqual(self.desktop.stat().st_mode & 0o777, 0o644)
        result = self.cli('status')
        self.assertEqual(result['active'], str(active))
        self.assertEqual(result['previous'], str(previous) if previous else None)


class Lifecycle(Sandbox):
    def test_stage_switch_undo_remove(self):
        self.cli('install', archive(51), '--no-activate')
        self.assertIsNone(self.cli('status')['active'])
        self.assertFalse(self.cli('remove-shortcut')['removed'])
        self.assertFalse(self.data.exists())
        self.cli('switch', 51)
        self.check_menu(51)
        with self.assertRaises(ValueError):
            self.cli('rollback')
        self.cli('install', archive(53))
        self.check_menu(53, 51)
        before = self.desktop.stat()
        self.cli('switch', 53)
        self.assertTrue(os.path.samestat(before, self.desktop.stat()))
        self.cli('rollback')
        self.check_menu(51, 53)
        self.cli('rollback')
        self.check_menu(53, 51)
        self.assertTrue(self.cli('remove-shortcut')['removed'])
        self.assertFalse(self.cli('remove-shortcut')['removed'])
        self.assertFalse(self.desktop.exists())
        self.cli('verify', 51)
        self.cli('switch', 53)
        self.check_menu(53)

    def test_first_activation_of_verified_directory(self):
        self.prefix.mkdir(parents=True)
        snapshot(Path(archive(51)), self.prefix, archive(51), folder(51))
        self.assertTrue(self.cli('verify', 51)['local'])
        self.assertFalse((self.prefix / app.KEY).exists())
        self.cli('switch', 51)
        self.check_menu(51)
        self.assertEqual((self.prefix / app.KEY).stat().st_mode & 0o777, 0o600)

    def test_default_data_home(self):
        del os.environ['XDG_DATA_HOME']
        self.desktop = self.home / '.local/share/applications' / app.DESKTOP
        self.cli('install', archive(51))
        self.check_menu(51)

    def test_root_relative_and_unsafe_paths(self):
        with mock.patch.object(os, 'geteuid', return_value=0), self.assertRaises(ValueError):
            self.cli('install', archive(51))
        os.environ['XDG_DATA_HOME'] = 'relative'
        with self.assertRaises(ValueError):
            self.cli('install', archive(51))
        os.environ['XDG_DATA_HOME'] = str(self.data)
        for path in [Path('relative'), self.home / 'child/../up',
                     *(self.home / ('bad' + c) for c in '%"\n\\;:$=\x60')]:
            self.prefix = path
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.cli('install', archive(51))
        self.assertFalse(self.data.exists())

    def test_separate_payload_and_applications(self):
        for path in (self.prefix / folder(51), self.home):
            os.environ['XDG_DATA_HOME'] = str(path)
            if path == self.home:
                self.prefix = self.home / 'applications' / 'nested'
            with self.assertRaises(ValueError):
                self.cli('install', archive(51))
            self.assertFalse(self.prefix.exists())

    def test_foreign_edits_copies_links_and_permissions(self):
        self.cli('install', archive(51))
        original = self.desktop.read_bytes()
        other = self.home / 'other'
        other.write_bytes(original)
        for kind in ('foreign', 'edited', 'copy', 'hardlink', 'symlink', 'broken', 'mode'):
            with self.subTest(kind=kind):
                if kind == 'foreign':
                    self.desktop.write_bytes(b'unrelated')
                elif kind == 'edited':
                    self.desktop.write_bytes(original.replace(b'Active=51', b'Active=53'))
                elif kind == 'copy':
                    self.desktop.rename(self.home / 'saved')
                    self.desktop.write_bytes(original)
                else:
                    self.desktop.unlink()
                    if kind == 'hardlink':
                        os.link(other, self.desktop)
                    elif kind == 'mode':
                        self.desktop.write_bytes(original)
                        self.desktop.chmod(0o666)
                    else:
                        self.desktop.symlink_to(other if kind == 'symlink' else self.home / 'absent')
                before = self.desktop.lstat()
                for cmd in [('remove-shortcut',), ('switch', 51), ('install', archive(53))]:
                    with self.assertRaises(ValueError):
                        self.cli(*cmd)
                self.assertEqual(before, self.desktop.lstat())
                self.assertEqual(original, other.read_bytes())
                self.assertFalse((self.prefix / folder(53)).exists())

    def test_reject_symlink_parent_and_directory_collision(self):
        self.data.symlink_to(self.home, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.cli('install', archive(51))
        self.assertFalse((self.home / 'applications').exists())
        self.data.unlink()
        dest = self.prefix / folder(51)
        dest.mkdir(parents=True, exist_ok=True)
        with self.assertRaises(ValueError):
            self.cli('install', archive(51))
        self.assertEqual(list(dest.iterdir()), [])
        dest.rmdir()
        dest.symlink_to(self.home, target_is_directory=True)
        for args in [('switch', 51), ('install', archive(51))]:
            with self.assertRaises(ValueError):
                self.cli(*args)

    def test_invalid_key_or_different_prefix(self):
        self.cli('install', archive(51))
        first = self.prefix
        self.prefix = self.home / 'другая установка'
        self.cli('install', archive(53), '--no-activate')
        for args in [('remove-shortcut',), ('switch', 53)]:
            with self.assertRaises(ValueError):
                self.cli(*args)
        app.key_for(self.prefix, create=True)
        with self.assertRaisesRegex(ValueError, 'другой установкой'):
            self.cli('remove-shortcut')
        self.prefix = first
        self.check_menu(51)
        (first / app.KEY).chmod(0o644)
        with self.assertRaises(ValueError):
            self.cli('remove-shortcut')
        self.assertTrue(self.desktop.exists())

    def test_refuse_bad_audit_unknown_versions_and_missing_execute_bit(self):
        self.cli('install', archive(51))
        for args in [('switch', '../51'), ('install', archive(999)), ('install', archive(51))]:
            with self.assertRaises(ValueError):
                self.cli(*args)
        with mock.patch.object(self.checks, 'inspect', return_value=dict(local=False, findings=[])):
            with self.assertRaises(ValueError):
                self.cli('install', archive(53))
        self.assertFalse((self.prefix / folder(53)).exists())
        self.assertEqual(list(self.prefix.glob('.dawlab-stage-*')), [])
        self.cli('install', archive(53))
        (self.prefix / folder(51) / app.NEW).chmod(0o644)
        with self.assertRaises(ValueError):
            self.cli('rollback')
        self.check_menu(53, 51)

    def test_failed_publication_preserves_previous_and_allows_retry(self):
        self.cli('install', archive(51))
        with mock.patch.object(os, 'replace', side_effect=OSError('full')), self.assertRaises(ValueError):
            self.cli('install', archive(53))
        self.check_menu(51)
        self.assertEqual(list(self.desktop.parent.iterdir()), [self.desktop])
        self.cli('switch', 53)
        self.check_menu(53, 51)

    def test_first_publish_collision_keeps_foreign_file(self):
        link = os.link

        def collision(source, target):
            target.write_bytes(b'other writer')
            link(source, target)

        with mock.patch.object(os, 'link', side_effect=collision), self.assertRaises(ValueError):
            self.cli('install', archive(51))
        self.assertEqual(self.desktop.read_bytes(), b'other writer')
        self.assertEqual(list(self.desktop.parent.iterdir()), [self.desktop])

    def test_recheck_ownership_after_audit(self):
        self.cli('install', archive(51))
        self.cli('install', archive(53), '--no-activate')

        def edit(*args):
            self.desktop.write_bytes(b'changed')
            return inspect(*args)

        self.checks.inspect = edit
        with self.assertRaises(ValueError):
            self.cli('switch', 53)
        self.assertEqual(self.desktop.read_bytes(), b'changed')

    def test_writable_payload_prevents_switch(self):
        self.cli('install', archive(51))
        self.cli('install', archive(53), '--no-activate')
        (self.prefix / folder(53) / 'share').chmod(0o775)
        with self.assertRaises(ValueError):
            self.cli('switch', 53)
        self.check_menu(51)

    def test_lock_contention(self):
        self.cli('install', archive(51))
        with app.directory(self.prefix, False), self.assertRaises(BlockingIOError):
            self.cli('remove-shortcut')
        self.check_menu(51)


class RealBoxes(Sandbox):
    def check_gio(self, version):
        # Parse only. Never invoke launch(), the action or any child process.
        from gi.repository import GLib, GioUnix

        info = GioUnix.DesktopAppInfo.new_from_filename(str(self.desktop))
        self.assertEqual(info.list_actions(), ['NewProject'])
        keys = GLib.KeyFile.new()
        keys.load_from_file(str(self.desktop), GLib.KeyFileFlags.KEEP_TRANSLATIONS)
        action = 'Desktop Action NewProject'
        self.assertEqual(keys.get_locale_string(action, 'Name', 'ru'), 'Новый проект')
        root = self.prefix / folder(version)
        for command, name in [(info.get_commandline(), app.START), (keys.get_string(action, 'Exec'), app.NEW)]:
            ok, argv = GLib.shell_parse_argv(command)
            self.assertTrue(ok)
            self.assertEqual(argv, [str(root / name)])
        # Some GLib versions split this informational field on the first space.
        if info.get_executable() != str(root / app.START):
            print(f'GIO {version}: get_executable differs, both parsed Exec commands match', file=sys.stderr)

    def test_boxes(self):
        if ARCHIVES is None:
            self.skipTest('supply --archives and --tools for full offline verification')
        self.checks = app.acceptance(TOOLS)
        self.desktop.parent.mkdir(parents=True)
        neighbor = self.desktop.with_name('other.desktop')
        neighbor.write_bytes(b'keep')
        prior, current = VERSIONS[-2:]
        bad = self.home / archive(current)
        bad.write_bytes(b'bad archive')
        with bad.with_name(bad.name + '.sha256').open('w') as out:
            out.write(f'{self.checks.ARCHIVES[bad.name][1]}  {bad.name}\n')
        with self.assertRaisesRegex(ValueError, 'archive_digest'):
            self.cli('install', bad)
        self.assertFalse(self.desktop.exists())
        self.assertEqual(list(self.prefix.iterdir()), [])
        last = None
        for n in VERSIONS:
            result = self.cli('install', ARCHIVES / archive(n))
            self.assertTrue(result['local'])
            self.assertEqual(result['manifest_sha256'], self.checks.ARCHIVES[archive(n)][2])
            self.check_menu(n, last)
            if WITH_GIO:
                self.check_gio(n)
            last = n
        target = self.prefix / folder(prior) / app.START
        data = target.read_bytes()
        target.write_bytes(data + b'\n')
        with self.assertRaisesRegex(ValueError, 'checksum_mismatch'):
            self.cli('rollback')
        self.check_menu(current, prior)
        target.write_bytes(data)
        self.cli('rollback')
        self.check_menu(prior, current)
        self.cli('switch', current)
        self.check_menu(current, prior)
        self.cli('remove-shortcut')
        self.assertFalse(self.desktop.exists())
        self.assertEqual(neighbor.read_bytes(), b'keep')
        for n in VERSIONS:
            self.assertTrue((self.prefix / folder(n) / app.START).is_file())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archives', type=Path)
    parser.add_argument('--tools', type=Path, default=TOOLS)
    parser.add_argument('--versions', type=int, nargs='+', default=VERSIONS)
    parser.add_argument('--gio', action='store_true', help='also parse real entries via PyGObject GioUnix')
    args = parser.parse_args()
    if args.gio and not args.archives:
        parser.error('--gio needs --archives')
    WITH_GIO = args.gio
    VERSIONS = args.versions
    if len(VERSIONS) < 2 or len(set(VERSIONS)) != len(VERSIONS):
        parser.error('specify at least two distinct versions')
    ARCHIVES = args.archives.absolute() if args.archives else None
    TOOLS = args.tools.absolute()
    # Block child processes and networking even when the real archives are absent.
    sys.addaudithook(app.acceptance(TOOLS).offline)
    unittest.main(argv=[sys.argv[0]], verbosity=2)
