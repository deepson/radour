#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Relocatable D5 archive for the built-in synthetic ACE fixture only."""
import argparse
import contextlib
import ctypes
import io
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
import zipfile
import zlib

sys.dont_write_bytecode = True
import freeze
from effect_cache import FX_AUDIO, FX_PREFIX, fx_prepare, fx_run_copy, fx_snapshot, fx_transform
from freeze import accuracy
from safety import (AUDIO, END, FILES, TICKS, XML, directory, read_file, require, seal, snapshot,
                    wave_pcm, write_new)
from session_cache import check_tree, copy_tree, sha


# BEGIN standalone archive
D5_FORMAT = "dawlab-synthetic-ace-v1"
D5_LIMIT = 20 << 20
D5_DIRS = ("analysis", "dead", "export", "externals", "interchange", "interchange/Fixture",
           AUDIO, "interchange/Fixture/midifiles", "peaks", "plugins")
D5_FILES = {"dry": (*FILES, XML + ".bak"), "original": (*FILES, XML + ".bak", "instant.xml"),
            "baked": (*FILES, XML + ".bak", "instant.xml", *FX_AUDIO)}
D5_MARK = b"DAWLab-D5-v1:"
D5_UUID = rb'uuid="[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"'
D5_TIME = rb'timestamp="[0-9]{1,12}"'
# The integrator may relink between creating and opening a package. Only
# the identical pair of DAWLab 9.8 build stamps can vary. DSP identity,
# serialization, all media and all comparisons below must still match.
D5_VERSION = rb'<ProgramVersion created-with="(DAWLab 9\.8-[0-9]{1,6}-g[0-9a-f]{7,40})" modified-with="\1"/>'


def archive_cuts(tail):
    # Starts of phrases 2 and 401, then the dry end and the explicit tail.
    return [0, 303, 94999, END, END + tail]


def split_baked(original, pcm, tail):
    """Split after processing, never restart an effect at a clip boundary."""
    baked = fx_transform(original, pcm, tail)
    root = ET.fromstring(baked[XML])
    playlist = root.find("Playlists/Playlist")
    first = playlist.find("Region")
    playlist.remove(first)
    counter = int(root.attrib["id-counter"])
    cuts = archive_cuts(tail)
    for i, (start, end) in enumerate(zip(cuts, cuts[1:])):
        attrs = dict(first.attrib, id=str(counter + i), name=f"D5 ACE {i + 1}",
                     start=f"a{start * TICKS}", length=f"a{(end - start) * TICKS}@a{start * TICKS}")
        attrs["layering-index"] = str(i)
        ET.SubElement(playlist, "Region", attrs)
    root.set("id-counter", str(counter + 3))
    baked[XML] = ET.tostring(root, encoding="utf-8", xml_declaration=True)
    return baked


def match_fixture(fresh, stored):
    """Permit only the seed UUID, creation timestamp and strictly formatted 9.8 build stamp."""
    require(set(fresh) == set(stored), "Unexpected fixture inventory")
    for name in fresh:
        expected = fresh[name]
        if name in (XML, XML + ".bak"):
            for pattern in (D5_UUID, D5_TIME, D5_VERSION):
                variables = [m.group() for m in re.finditer(pattern, stored[name])]
                require(len(variables) == len(re.findall(pattern, expected)) <= 1, "Invalid synthetic identity")
                if variables:
                    expected = re.sub(pattern, variables[0], expected)
        require(expected == stored[name], "Snapshot does not match the built-in fixture")


def archive_render(job, tail, saved=None):
    """Recreate all trusted inputs first. No unverified project bytes can reach Ardour."""
    require(type(tail) is int and 1 <= tail <= 48000, "Invalid tail cutoff")
    dry = job.files
    original = fx_prepare(job, tail)
    if saved is not None:
        match_fixture(dry, saved["dry"])
        match_fixture(original, saved["original"])
        dry, original = saved["dry"], saved["original"]
        require(original[XML + ".bak"] == dry[XML] and
                re.findall(D5_UUID, dry[XML]) == re.findall(D5_UUID, original[XML]) and
                re.findall(D5_TIME, dry[XML]) == re.findall(D5_TIME, original[XML]) and
                re.findall(D5_VERSION, dry[XML]) == re.findall(D5_VERSION, original[XML]) ==
                re.findall(D5_VERSION, dry[XML + ".bak"]), "Mixed fixture identities")
    with tempfile.TemporaryDirectory(dir=job.tmp) as folder:
        target = Path(folder) / "Fixture"
        copy_tree(dry, target)
        source_info, source = job.worker(Path(folder), "playlist", 1, 0, -1)
        check_tree(dry, target)
    dry_pcm = wave_pcm(source, END, 2)
    require(source_info["regions"] == "500" and source_info["pcm"] == sha(dry_pcm), "Incomplete dry playback")
    _, restored_input = fx_run_copy(job, original, "fx-dry", 3, tail)
    require(restored_input == dry_pcm + bytes(8 * tail), "Restored dry audio differs")
    info, prefix = fx_run_copy(job, original, "fx-freeze", 2, tail)
    require(info["status"] == "verified" and info["hit_calls"] == "0" and
            info["invalidation"] == "Stale->Empty", "Missing cache verification")
    _, reference = fx_run_copy(job, original, "fx-reference", 2, tail)
    require(reference == prefix and any(x or y for x, y in struct.iter_unpack("<ff", prefix[END * 8:])),
            "Prefix mismatch or silent tail")
    baked = split_baked(original, prefix, tail)
    if saved is not None:
        require(saved["baked"] == baked, "Archived bake differs from current ACE render")
        baked = saved["baked"]
    _, replay = fx_run_copy(job, baked, "fx-split-playlist", 1, tail)
    require(prefix == replay, "Baked region boundary changed prefix samples")
    _, after = fx_run_copy(job, baked, "fx-split", 1, tail)
    _, restored = fx_run_copy(job, original, "fx-reference", 3, tail)
    require(restored == after and restored != prefix, "Restored EQ output mismatch")
    trees = dict(dry=dry, original=original, baked=baked)
    proof = dict(format=D5_FORMAT, prefix=FX_PREFIX, tail=tail, cuts=archive_cuts(tail), rate=48000,
                 channels=2, dry_regions=500, baked_regions=4, restored_regions=500, key=info["key"],
                 trees={k: seal(v) for k, v in trees.items()}, dry_pcm=sha(dry_pcm),
                 restored_input_pcm=sha(restored_input[:END * 8]), prefix_pcm=sha(prefix),
                 replay_pcm=sha(replay), baked_pcm=sha(after), restored_pcm=sha(restored),
                 **accuracy(after, restored))
    job.unchanged()
    return trees, proof


def archive_manifest(proof):
    return (json.dumps(proof, sort_keys=True, allow_nan=False, separators=(",", ":")) + "\n").encode()


def archive_encode(trees, proof):
    entries = {"manifest.json": archive_manifest(proof)}
    for part, names in D5_FILES.items():
        files = trees[part]
        require(set(files) == set(D5_DIRS) | set(names) and all(files[d] is None for d in D5_DIRS),
                "Unknown session file")
        entries.update({f"{part}/Fixture/{name}": files[name] for name in names})
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", allowZip64=False) as archive:
        for name, data in sorted(entries.items()):
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = (stat.S_IFREG | 0o600) << 16
            archive.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=1)
        archive.comment = D5_MARK + bytes(64)
    body = stream.getvalue()[:-64]
    return body + sha(body).encode("ascii")


def archive_decode(blob):
    """Read fixed names in memory. Never extract paths or use XML from the ZIP as instructions."""
    paths = {"manifest.json", *(f"{part}/Fixture/{name}" for part, names in D5_FILES.items() for name in names)}
    require(128 < len(blob) <= D5_LIMIT and blob.startswith(b"PK\x03\x04") and
            blob[:-64].endswith(D5_MARK) and sha(blob[:-64]).encode("ascii") == blob[-64:], "Archive digest mismatch")
    # Bound the central directory itself before constructing ZipFile.
    end = len(blob) - 64 - len(D5_MARK) - 22
    signature, disk, first, here, total, size, offset, comment = struct.unpack_from("<4s4H2LH", blob, end)
    require(signature == b"PK\x05\x06" and disk == first == 0 and here == total == len(paths) and
            size == sum(46 + len(name) for name in paths) and offset + size == end and
            comment == 64 + len(D5_MARK), "Unexpected ZIP inventory")
    with zipfile.ZipFile(io.BytesIO(blob)) as archive:
        require(archive.namelist() == sorted(paths) and archive.comment == D5_MARK + blob[-64:],
                "Missing, duplicate or unapproved ZIP member")
        require(sum(i.file_size for i in archive.infolist()) <= D5_LIMIT, "Oversized archive")
        for item in archive.infolist():
            require(item.orig_filename == item.filename and not item.flag_bits and not item.extra and
                    not item.comment and item.compress_type == zipfile.ZIP_DEFLATED and
                    stat.S_ISREG(item.external_attr >> 16) and 0 < item.file_size <= (4 << 20),
                    "Invalid ZIP member")
        require(archive.getinfo("manifest.json").file_size < 4096, "Oversized manifest")
        data = archive.read("manifest.json")
        proof = json.loads(data)
        require(isinstance(proof, dict) and proof.get("format") == D5_FORMAT and proof.get("prefix") == FX_PREFIX
                and type(proof.get("tail")) is int and 1 <= proof["tail"] <= 48000 and
                archive_manifest(proof) == data, "Unexpected archive manifest")
        require(proof.get("cuts") == archive_cuts(proof["tail"]) and
                (proof.get("rate"), proof.get("channels"), proof.get("dry_regions"),
                 proof.get("baked_regions"), proof.get("restored_regions")) == (48000, 2, 500, 4, 500) and
                proof.get("compared_samples") == 2 * (END + proof["tail"]) and
                proof.get("mismatched_samples") == proof.get("max_abs_error") == proof.get("rms_error") == 0,
                "Invalid render proof")
        for a, b in (("dry_pcm", "restored_input_pcm"), ("prefix_pcm", "replay_pcm"), ("baked_pcm", "restored_pcm")):
            require(re.fullmatch("[a-f0-9]{64}", proof[a]) and proof[a] == proof[b], "Invalid signal digest")
        trees = {}
        for part, names in D5_FILES.items():
            files = dict.fromkeys(D5_DIRS)
            files.update({name: archive.read(f"{part}/Fixture/{name}") for name in names})
            require(seal(files) == proof["trees"][part], "Changed session payload")
            trees[part] = files
    require(trees["original"][XML + ".bak"] == trees["dry"][XML] and
            all(trees["dry"][name] == trees["original"][name] == trees["baked"][name]
                for name in FILES if name != XML), "Mismatched dry sources")
    return trees, proof


def archive_path(path):
    path = path.absolute()
    require(path.name.endswith(".d5.zip") and len(path.name) > 7, "Expected a .d5.zip archive")
    return path


def archive_load(path, expected=None):
    raw = read_file(archive_path(path), D5_LIMIT)
    digest = sha(raw)
    require(expected is None or expected == digest, "Wrong external SHA-256")
    trees, proof = archive_decode(raw)
    return trees, proof, digest


def archive_commit(parent, nonce, name):
    """Same-parent commit even under Landlock without cross-directory REFER."""
    libc = ctypes.CDLL(None, use_errno=True)
    require(hasattr(libc, "renameat2"), "Linux renameat2 required")
    if libc.renameat2(parent, os.fsencode(nonce), parent, os.fsencode(name), 1):  # RENAME_NOREPLACE
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), name)


def archive_publish(destination, prepare, *, folder=False):
    destination = destination.absolute()
    require(destination.name not in ("", ".", ".."), "Specify a new destination")
    with directory(destination.parent) as parent:
        try:
            os.stat(destination.name, dir_fd=parent, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            raise FileExistsError("Destination exists")
        nonce = ".d5-stage-" + secrets.token_hex(16)
        if folder:
            os.mkdir(nonce, 0o700, dir_fd=parent)
            try:
                fd = os.open(nonce, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
            except BaseException:
                os.rmdir(nonce, dir_fd=parent)
                raise
        else:
            fd = os.open(nonce, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=parent)
        committed = False
        warnings = []

        def same_stage():
            return os.path.samestat(os.fstat(fd), os.stat(nonce, dir_fd=parent, follow_symlinks=False))

        try:
            report = prepare(destination.parent / nonce, fd)
            os.fsync(fd)
            require(same_stage(), "Staging item moved")
            archive_commit(parent, nonce, destination.name)
            committed = True
            try:
                os.fsync(parent)
            except OSError as error:
                warnings.append(f"Published, durability unknown: {error}")
        finally:
            try:
                if not committed:
                    with contextlib.suppress(FileNotFoundError):
                        if same_stage():
                            if folder:
                                shutil.rmtree(nonce, dir_fd=parent)
                            else:
                                os.unlink(nonce, dir_fd=parent)
            finally:
                os.close(fd)
        return dict(report, destination=str(destination), warnings=warnings)


def archive_restore(path, trees, proof):
    for part, files in trees.items():
        parent = path / ("restored" if part == "original" else part)
        parent.mkdir(mode=0o700)
        target = parent / "Fixture"
        copy_tree(files, target)
        check = snapshot(target) if part == "dry" else fx_snapshot(target, baked=part == "baked")
        require(check == files, "Restored tree differs from archive")
        for folder in [*(target / d for d in reversed(D5_DIRS)), target, parent]:
            with directory(folder) as fd:
                os.fsync(fd)
    write_new(path / "manifest.json", archive_manifest(proof))
    require(read_file(path / "manifest.json") == archive_manifest(proof), "Incomplete manifest")
    with directory(path) as fd:
        os.fsync(fd)


def archive_action(args, make_job):
    path = archive_path(args.archive)
    if args.action == "verify":
        _, proof, digest = archive_load(path, args.sha256)
        return dict(status="intact", sha256=digest, dsp=False, tail=proof["tail"])

    restoring = args.action == "restore"

    def prepare(target, fd):
        if restoring:
            trees, proof, digest = archive_load(path, args.sha256)
            tail = proof["tail"]
        else:
            tail = args.tail
            require(1 <= tail <= 48000, "Tail must be 1..48000")
        with tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp") as work:
            job = make_job(Path(work))
            checked, measured = archive_render(job, tail, trees if restoring else None)
        if restoring:
            require(archive_manifest(measured) == archive_manifest(proof), "Render proof changed")
            archive_restore(target, checked, measured)
            require(sha(read_file(path, D5_LIMIT)) == digest, "Archive changed during restore")
        else:
            blob = archive_encode(checked, measured)
            require(os.write(fd, blob) == len(blob), "Short archive write")
            copied = read_file(target, D5_LIMIT)
            require(copied == blob and archive_decode(copied) == (checked, measured), "Archive readback mismatch")
            digest = sha(blob)
        return dict(status="restored" if restoring else "created", sha256=digest, proof=measured)

    return archive_publish(args.dest if restoring else path, prepare, folder=restoring)


def archive_parser(prog=None):
    parser = argparse.ArgumentParser(prog=prog, description="Relocatable ACE proof for the synthetic D5 fixture.",
                                     allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    create = actions.add_parser("create", allow_abbrev=False, help="Create a new self-contained archive")
    verify = actions.add_parser("verify", allow_abbrev=False, help="Check integrity only, without DSP")
    restore = actions.add_parser("restore", allow_abbrev=False, help="Recheck in Dummy and publish three copies")
    for action in (create, verify, restore):
        action.add_argument("--archive", required=True, type=Path, help="Synthetic .d5.zip file")
    for action in (verify, restore):
        action.add_argument("--sha256", help="Optional expected whole-file digest from creation")
    create.add_argument("--prefix", choices=[FX_PREFIX], required=True)
    create.add_argument("--tail", type=int, required=True, help="Tail cutoff in frames (1..48000)")
    restore.add_argument("--dest", required=True, type=Path, help="New directory under an existing parent")
    return parser, (create, restore)


def archive_cli(args, make_job):
    try:
        report = archive_action(args, make_job)
        print(json.dumps(report, sort_keys=True))
        return 0
    except (OSError, ValueError, KeyError, TypeError, RecursionError, ET.ParseError, subprocess.SubprocessError,
            zipfile.BadZipFile, zlib.error, struct.error) as error:
        print(f"Refused: {error}", file=sys.stderr)
        return 1

# END standalone archive


def main(argv):
    parser, actions = archive_parser()
    for sub in actions:
        sub.add_argument("--build", type=Path, required=True, help="Trusted complete in-tree Linux Waf build")
    args = parser.parse_args(argv)
    return archive_cli(args, lambda work: freeze.Job(args.build, work))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
