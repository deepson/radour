#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline acceptance of pinned Linux previews. Never executes extracted code."""
import argparse
from collections import Counter
import hashlib
import importlib.util
import json
import lzma
import os
from pathlib import Path
import posixpath
import re
import shutil
import stat
import struct
import sys
import tarfile
import tempfile

ROOT = 'DAW-Lab-Linux-51'
ARCHIVE = 'DAW-Lab-Preview-51-linux-x86_64.tar.xz'
SHA = 'bba55f65ea78ca334e01233eca7e37d013644ea6bade7f7c9163aa8fa19feeb5'
MANIFEST = 'e7301d01aa431998ad4a76a2e756e839596f3d2b7b8ea8dc1b3526c410e33574'
ARCHIVES = {
    ARCHIVE: (ROOT, SHA, MANIFEST),
    'DAW-Lab-Preview-67-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-67',
        '797c55e9572107a63e89d1dbac7639454b20dcfd7cdbf7fdf504c456667c22dc',
        '0c188e3b706037902ea23c66b3f0af40b47f4056c79c74e03f4fb0be91812a61'),
    'DAW-Lab-Preview-66-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-66',
        '04b3847a278353b33cd5a5939b5fcf6bcfbb04e17385a4065814562b893ee155',
        '30f5e164e5ac4150f51095be9dcbdec8bb5ac5f306e5f36f5939e92f840f8d9f'),
    'DAW-Lab-Preview-65-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-65',
        '6db705683d5709876ff3466a38f9b543e98c0d5e4f87803695bdcf907d6282d9',
        '5b5e38c7b57e2a44f742deba383201108533380333172c66a303db40e25c4570'),
    'DAW-Lab-Preview-64-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-64',
        '30e57c9d56e30e6c4511ca33ac6cd2c6d08daeedb522dc08c1879f34f3279b62',
        'c49f47e18f51c47c23e41665b3cf0383825939f98007674e24181131747189e0'),
    'DAW-Lab-Preview-63-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-63',
        'fb157e98e936004f79bb0346828fd022774f6859faa28e12a6835a4771d5e3e2',
        'e4f9d5b77045ee6f8b77c928fb7c96d7f45dc6ecd7cb796cf9969ae396e289c1'),
    'DAW-Lab-Preview-62-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-62',
        'c6c9626bd39129a0d22bfc7fb08d4f0ef70e2b4b0a2f134a266e6c1813ac1bac',
        '089acc3d25c7c68e8f041c435b4a73bd66c470bf86873be4c4cb01d877fa5f76'),
    'DAW-Lab-Preview-61-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-61',
        '14fadfb1a1374887b5a453a7d5bd148e24e10bc010481e48ad19c68976af80d6',
        '94ee3cbd90feea4e71f0f44ea317d078d3fdce5889a938e486483bfadce68180'),
    'DAW-Lab-Preview-57-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-57',
        'a88208b7b2534f00e88ce69d0240e807c1bbc49b248a0402ee251f5808e47535',
        'a071bab6b92c2d608bec76f6da9be4cb05ff4921c7e9a0cf74fae454b2e67ecd'),
    'DAW-Lab-Preview-53-linux-x86_64.tar.xz': (
        'DAW-Lab-Linux-53',
        'a4524f35a50cd1ff2d7bc4c855dec797be31b918e1ef1da490f7a21439031260',
        '24f17884c6999d6395f779f7d11a50d9132aa5f14d3f58a8afd5344c6fc12e43'),
}
MIB = 1024**2
MODES = {tarfile.DIRTYPE: {0o755}, tarfile.REGTYPE: {0o644, 0o755}, tarfile.SYMTYPE: {0o777}}


def offline(event, args):
    if event.startswith(('subprocess.', 'socket.')) or event in (
            'os.system', 'os.exec', 'os.spawn', 'os.posix_spawn', 'os.fork', 'os.forkpty', 'ctypes.dlopen'):
        raise RuntimeError('external execution and network are disabled')


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def copy_checked(path, destination, limit):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as src:
        before = os.fstat(fd)
        check(stat.S_ISREG(before.st_mode) and 0 < before.st_size <= limit, 'invalid_input')
        digest = hashlib.sha256()
        for block in iter(lambda: src.read(MIB), b''):
            check(destination.tell() + len(block) <= limit, 'input_limit')
            digest.update(block)
            destination.write(block)
        after = os.fstat(fd)
        check(before.st_ctime_ns == after.st_ctime_ns and before.st_size == destination.tell(), 'input_changed')
        destination.seek(0)
        return digest.hexdigest()


def snapshot(path, private, expected, root=ROOT):
    # Reopen neither the caller's archive nor a public temporary pathname after hashing.
    with tempfile.TemporaryFile(dir=private) as sidecar:
        copy_checked(path.with_name(path.name + '.sha256'), sidecar, 4096)
        check(sidecar.read() == f'{expected}  {path.name}\n'.encode(), 'sidecar_mismatch')
    with tempfile.TemporaryFile(dir=private) as compressed, tempfile.TemporaryFile(dir=private) as raw:
        check(copy_checked(path, compressed, 256 * MIB) == expected, 'archive_digest')
        unpack_xz(compressed, raw)
        return extract(raw, private / ('Проверка установки ' + root.rsplit('-', 1)[-1]), root)


def unpack_xz(source, raw, limit=1024 * MIB):
    decoder = lzma.LZMADecompressor(format=lzma.FORMAT_XZ, memlimit=128 * MIB)
    while not decoder.eof:
        block = source.read(MIB) if decoder.needs_input else b''
        check(block or not decoder.needs_input, 'truncated_xz')
        raw.write(decoder.decompress(block, max_length=MIB))
        check(raw.tell() <= limit, 'expanded_limit')
    check(not decoder.unused_data and not source.read(1), 'extra_xz_data')
    raw.seek(0)


def clean(name):
    check(name and len(name.encode()) <= 4096 and name.isprintable()
          and not any(c in name for c in '\\:') and len(name.split('/')) <= 48, 'invalid_path')


def link_target(name, target):
    clean(target)
    parts = target.split('/')
    # Only leading ".." may ascend, and never above the installation root.
    parent = name.split('/')[:-1]
    while parts and parts[0] == '..':
        check(len(parent) > 1, 'external_link')
        parent.pop()
        parts.pop(0)
    check(parts and not any(p in ('', '.', '..') for p in parts), 'invalid_link')
    return '/'.join(parent + parts)


def plan(tar, root=ROOT):
    members, links = {}, {}
    for item in tar:
        name = item.name
        clean(name)
        check(len(members) < 8192 and name not in members, 'duplicate_or_limit')
        check(item.type in MODES and item.mode in MODES[item.type] and item.sparse is None, 'type_or_mode')
        check(item.uid == item.gid == item.mtime == 0 and not item.uname and not item.gname
              and set(item.pax_headers) <= {'path', 'linkpath'}, 'unexpected_metadata')
        check(0 <= item.size <= 256 * MIB and (item.isreg() or item.size == 0), 'member_size')
        if not members:
            check(name == root and item.isdir(), 'wrong_root')
        else:
            check(name.startswith(root + '/') and not any(p in ('', '.', '..') for p in name.split('/')),
                  'external_path')
            parent = members.get(posixpath.dirname(name))
            check(parent is not None and parent.isdir(), 'invalid_parent')
        if item.issym():
            links[name] = link_target(name, item.linkname)
        else:
            check(not item.linkname, 'unexpected_link')
        members[name] = item
    check(members and root + '/SHA256SUMS' in members and members[root + '/SHA256SUMS'].isreg(),
          'missing_manifest')
    for target in links:
        for _ in range(40):
            if target not in links:
                break
            target = links[target]
        check(target in members and members[target].isreg(), 'dangling_or_cyclic')
    return members


def extract(raw, destination, root=ROOT):
    # Validate the entire physical tree before creating anything. Install links last.
    with tarfile.open(fileobj=raw, mode='r:', encoding='utf-8', errors='strict') as tar:
        members = plan(tar, root)
        raw.seek(tar.offset)
        # Python tarfile writes two zero blocks FIRST, then aligns the
        # result to RECORDSIZE. With one block left the trailer is 21 blocks.
        end = 2 * tarfile.BLOCKSIZE
        expected = end + (-(tar.offset + end)) % tarfile.RECORDSIZE
        padding = raw.read(expected + 1)
        check(len(padding) == expected and not any(padding), 'tar_trailer')
        destination.mkdir(mode=0o700)
        for name, item in members.items():
            path = destination / name
            if item.isdir():
                path.mkdir()
            elif item.isreg():
                with tar.extractfile(item) as src, path.open('xb') as out:
                    shutil.copyfileobj(src, out, length=MIB)
                    check(out.tell() == item.size, 'short_file')
            else:
                continue
            path.chmod(item.mode)
        for name, item in members.items():
            path = destination / name
            if item.issym():
                path.symlink_to(item.linkname)
            check(stat.S_IMODE(path.lstat().st_mode) == item.mode, 'mode_changed')
    return destination / root


def helper(path):
    # Only a trusted external source checkout, never a module found in the tar.
    spec = importlib.util.spec_from_file_location('studio_' + path.stem, path)
    check(spec is not None and spec.loader is not None, 'missing_helper')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def elf_metadata(stream):
    """Read ELF64 dynamic dependencies and GNU versions without invoking a loader."""
    stream.seek(0)
    head = stream.read(64)
    check(head[:7] == b'\x7fELF\x02\x01\x01' and head[18:20] == b'\x3e\x00'
          and head[16:18] in (b'\x02\0', b'\x03\0'), 'wrong_elf_arch')
    phoff, base = struct.unpack_from('<QQ', head, 32)
    stride, total = struct.unpack_from('<HH', head, 54)
    interpreter = None
    if total:
        check(stride == 56 and total <= 2048, 'bad_program_headers')
        stream.seek(phoff)
        for tag, _, offset, _, _, length, _, _ in struct.iter_unpack('<IIQQQQQQ', stream.read(stride * total)):
            if tag == 3:
                check(0 < length < 1024, 'bad_interpreter')
                stream.seek(offset)
                interpreter = stream.read(length).rstrip(b'\0').decode('utf-8')
    width, count = struct.unpack_from('<HH', head, 58)
    check(base and width == 64 and 0 < count <= 4096, 'unavailable_section_table')
    stream.seek(base)
    sections = list(struct.iter_unpack('<IIQQQQIIQQ', stream.read(width * count)))
    check(len(sections) == count, 'short_section_table')
    requires, exports, needed = {}, set(), set()
    soname = None
    paths = []

    def read(section):
        offset, size = section[4:6]
        check(size <= 64 * MIB, 'oversize_section')
        stream.seek(offset)
        data = stream.read(size)
        check(len(data) == size, 'short_section')
        return data

    def label(offset):
        end = strings.find(b'\0', offset)
        check(offset < end <= offset + 4096, 'invalid_version_label')
        return strings[offset:end].decode('utf-8')

    for section in sections:
        if section[1] not in (6, 0x6ffffffe, 0x6ffffffd):
            continue
        check(section[6] < count, 'bad_string_index')
        data, strings = read(section), read(sections[section[6]])
        if section[1] == 6:  # SHT_DYNAMIC
            for tag, value in struct.iter_unpack('<QQ', data):
                if not tag:
                    break
                if tag == 1:  # DT_NEEDED
                    needed.add(label(value))
                elif tag == 14:
                    soname = label(value)
                elif tag in (15, 29):  # DT_RPATH, DT_RUNPATH
                    paths.append((tag, label(value)))
            continue
        pos = 0
        while True:
            if section[1] == 0x6ffffffe:  # SHT_GNU_verneed
                _, n, filename, aux, advance = struct.unpack_from('<HHIII', data, pos)
                names = requires.setdefault(label(filename), set())
                for i in range(n):
                    _, flags, _, name, step = struct.unpack_from('<IHHII', data, pos + aux)
                    if not flags & 2:  # VER_FLG_WEAK
                        names.add(label(name))
                    check(step or i + 1 == n, 'short_version_chain')
                    aux += step
            else:  # SHT_GNU_verdef, first auxiliary entry names the definition
                _, _, _, _, _, aux, advance = struct.unpack_from('<HHHHIII', data, pos)
                name, = struct.unpack_from('<I', data, pos + aux)
                exports.add(label(name))
            if not advance:
                break
            pos += advance
    return needed, requires, exports, soname, interpreter, paths


# The isolated peer drops LD_LIBRARY_PATH. Its dlopen target carries a
# transitive DT_RPATH for these two libraries, scoped to this one editor.
EQ_GUI = 'share/dawlab/editors/eq10q/lv2/dawlab-eq10q-ui.lv2/gui/'
EQ_ENTRY = EQ_GUI + 'eq10q_gui.so'
EQ_PRIVATE = {name: EQ_GUI + 'private/' + name
              for name in ('libgdkmm-2.4.so.1', 'libgtkmm-2.4.so.1')}


def closure(root, audit, inspector, runtime, plugins, search):
    """Check declared and recursively needed system libraries without invoking the loader."""
    declared = set(inspector.contents[audit.DEPS].decode().splitlines()[3:])
    for component in runtime['components'].values():
        declared.update(component['host_sonames'])
    for bundle in plugins['bundles'].values():
        for binary in bundle['binaries'].values():
            declared.update(binary['host_libraries'])

    core = {posixpath.basename(name): inspector.resolve(name) for name in inspector.files
            if posixpath.dirname(name) == audit.LIB.rstrip('/') and inspector.resolve(name) in inspector.needed}
    runtimes = {}
    for path in inspector.needed:
        if path.startswith('runtime/'):
            runtimes.setdefault(path.split('/')[1], {})[posixpath.basename(path)] = path
    pending, resolved, missing = declared.copy(), set(), set()
    required, provided = {}, {}
    peaks, interpreters, consumers = {}, set(), {}
    for path, needed in inspector.needed.items():
        family = path.split('/')[1] if path.startswith('runtime/') else 'studio'
        internal = core if family == 'studio' else runtimes[family]
        with (root / path).open('rb') as stream:
            observed, needs, provided[path], soname, interpreter, paths = elf_metadata(stream)
            if path == EQ_ENTRY:
                check(paths == [(15, '$ORIGIN/private')], 'unexpected_eq10q_rpath')
                check(EQ_PRIVATE.keys() <= needed and all(p in inspector.needed for p in EQ_PRIVATE.values()),
                      'missing_eq10q_private_library')
                internal = EQ_PRIVATE
            elif path in EQ_PRIVATE.values():
                check(EQ_ENTRY in inspector.needed and EQ_PRIVATE.get(soname) == path and not paths,
                      'unexpected_eq10q_provider')
                internal = EQ_PRIVATE
            elif path.startswith('share/dawlab/editors/') and path.endswith(('-peer', '/libcalflv2gui.so')):
                internal = {}
            pending.update(needed - internal.keys())
            if interpreter:
                interpreters.add(interpreter)
            check(observed == needed, 'dynamic_section_mismatch')
        for lib, names in needs.items():
            required.setdefault(internal.get(lib, lib), set()).update(names)
            for version in names:
                consumers.setdefault((family, version), []).append(path)
                match = re.fullmatch(r'(GLIBC|GLIBCXX|CXXABI|GCC)_([0-9.]+)', version)
                if match:
                    tags = peaks.setdefault(family, {})
                    tags[match[1]] = max(tags.get(match[1], ()), tuple(map(int, match[2].split('.'))))
    initial = pending.copy()
    while pending:
        lib = pending.pop()
        if lib in resolved or lib in missing:
            continue
        check(audit.SONAME.fullmatch(lib), 'bad_provider_name')
        path = next((Path(p) / lib for p in search if (Path(p) / lib).is_file()), None)
        if path is None:
            missing.add(lib)
            continue
        with path.open('rb') as stream:
            needed, needs, provided[lib], soname, _, _ = elf_metadata(stream)
            check(soname == lib, 'wrong_provider_soname: ' + lib)
        resolved.add(lib)
        pending.update(needed)
        for provider, names in needs.items():
            required.setdefault(provider, set()).update(names)
    unmet = {key: sorted(names - provided.get(key, set())) for key, names in required.items()
             if names - provided.get(key, set())}
    commands = {'/bin/bash', '/bin/sh', '/usr/bin/python3', '/usr/bin/env', '/usr/bin/readlink'} | interpreters
    missing.update(p for p in commands if not Path(p).is_file() or not os.access(p, os.X_OK))
    maxima = {group: {k: '.'.join(map(str, v)) for k, v in tags.items()} for group, tags in peaks.items()}
    examples = {group: {k: sorted(consumers[group, k + '_' + v])[:3] for k, v in tags.items()}
                for group, tags in maxima.items()}
    return dict(interpreters=sorted(interpreters), max_version_examples=examples,
                declared=len(declared), host_elf=len(resolved), studio_elf=len(inspector.needed),
                extra_transitive=sorted(resolved - initial), missing=sorted(missing),
                missing_versions=unmet, provider_version_pairs=sum(map(len, required.values())),
                max_required=maxima)


def inspect(root, audit, paths, manifest=MANIFEST, digest=SHA):
    inspector = audit.Auditor()
    result = inspector.audit(root, require_lv2=True, require_runtime=False, manifest_sha256=manifest)
    result['archive_sha256'] = digest
    result['helpers'] = {Path(h.__file__).name: hashlib.sha256(Path(h.__file__).read_bytes()).hexdigest()
                         for h in (audit, paths)}
    entries = Counter('link' if p.is_symlink() else 'directory' if p.is_dir() else 'file' for p in root.rglob('*'))
    entries['directory'] += 1
    result['entries'] = dict(entries)
    if result['local']:
        runtime = json.loads(inspector.contents[audit.RINFO])
        plugins = json.loads(inspector.contents[audit.LINFO])
        markers = paths.report(root)
        result['path_markers'] = {k: markers[k] for k in ('rule_counts', 'cause_counts')}
        result['components'] = dict(runtime_files=len(runtime['files']), lv2_files=len(plugins['files']),
                                    runtime_missing_materials=runtime['missing_materials'],
                                    lv2_blockers=plugins['publication_blockers'])
        deps = closure(root, audit, inspector, runtime, plugins, audit.HOST)
        result['dependencies'] = deps
        if deps['missing'] or deps['missing_versions']:
            result.update(local=False, redistributable=False)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', type=Path)
    parser.add_argument('--tools', type=Path, default=Path(__file__).resolve().parents[1],
                        help='trusted distribution directory with audit.py and path_report.py')
    parser.add_argument('--release', action='store_true', help='also fail on unresolved publication checks')
    args = parser.parse_args()
    try:
        check(args.archive.name in ARCHIVES, 'wrong_file')
        folder, digest, manifest = ARCHIVES[args.archive.name]
        audit = helper(args.tools / 'audit.py')
        paths = helper(args.tools / 'path_report.py')
        with tempfile.TemporaryDirectory(prefix='studio-check-', dir='/tmp') as tmp:
            root = snapshot(args.archive, Path(tmp), digest, folder)
            result = inspect(root, audit, paths, manifest, digest)
    except (OSError, EOFError, ValueError, tarfile.TarError, lzma.LZMAError, struct.error) as error:
        print(json.dumps(dict(local=False, redistributable=False, error=str(error))))
        return 1
    print(json.dumps(result, indent=2, sort_keys=True, ensure_ascii=False))
    return 1 if not result['local'] else 2 if args.release and not result['redistributable'] else 0


if __name__ == '__main__':
    sys.addaudithook(offline)
    sys.exit(main())
