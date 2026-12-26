# SPDX-License-Identifier: GPL-3.0-or-later
"""Strict checks for this one synthetic fixture, not a general Ardour importer."""
import contextlib
import hashlib
import os
from pathlib import Path
import stat
import struct
import tempfile
import xml.etree.ElementTree as ET


XML = "Fixture.ardour"
AUDIO = "interchange/Fixture/audiofiles"
TAKES = ("take0.wav", "take1.wav")
FILES = (XML,) + tuple(f"{AUDIO}/{name}" for name in TAKES)
END = 118706
TICKS = 282240000 // 48000  # Temporal superclock ticks per sample
DIR_FLAGS = os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW


def require(condition, message):
    if not condition:
        raise ValueError(message)


@contextlib.contextmanager
def directory(path):
    """Pin each component. An O_NOFOLLOW on the last file alone is insufficient."""
    require(path.is_absolute() and ".." not in path.parts, "Absolute local path required")
    fd = os.open("/", DIR_FLAGS)
    try:
        for component in path.parts[1:]:
            child = os.open(component, DIR_FLAGS, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd
    finally:
        os.close(fd)


def read_file(path, limit=8 << 20):
    with directory(path.parent) as parent:
        meta = os.stat(path.name, dir_fd=parent, follow_symlinks=False)
        require(stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1 and 0 < meta.st_size <= limit,
                f"Unsafe or empty file: {path.name}")
        fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(fd, "rb") as stream:
            require(os.path.samestat(meta, os.fstat(fd)), "File replaced")
            data = stream.read(limit + 1)
            require(len(data) == meta.st_size and os.fstat(fd).st_nlink == 1, "Short or changing file")
            return data


def write_new(path, data):
    with directory(path.parent) as parent:
        fd = os.open(path.name, os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_WRONLY, 0o600, dir_fd=parent)
        try:
            require(os.write(fd, data) == len(data), "Short write")
            os.fsync(fd)
        finally:
            os.close(fd)


def snapshot(folder, *, extra=()):
    """Read the whole dry session, including its backup. Never follow links."""
    result = {}

    def visit(path):
        with directory(path) as fd:
            for name in sorted(os.listdir(fd)):
                item = path / name
                rel = item.relative_to(folder)
                require(len(rel.parts) <= 5 and len(result) < 40, "Unexpected session tree")
                meta = os.stat(name, dir_fd=fd, follow_symlinks=False)
                if stat.S_ISDIR(meta.st_mode):
                    result[str(rel)] = None
                    visit(item)
                else:
                    require(str(rel) in (*FILES, XML + ".bak", *extra), "Unexpected session file")
                    result[str(rel)] = read_file(item)
    visit(folder)
    require(all(result.get(name) for name in FILES), "Missing session data")
    return result


def seal(files):
    digest = hashlib.sha256()
    for name, data in sorted(files.items()):
        digest.update(name.encode() + b"\0")
        digest.update(hashlib.sha256(data).digest() if data is not None else bytes(32))
    return digest.hexdigest()


def wave_pcm(data, frames, channels):
    """Accept only the two little-endian Float32 RIFF layouts produced here."""
    require(data[:4] == b"RIFF" and data[8:12] == b"WAVE" and
            struct.unpack_from("<I", data, 4)[0] == len(data) - 8, "Short or invalid RIFF")
    chunks = {}
    pos = 12
    while pos < len(data):
        require(pos + 8 <= len(data), "Short chunk header")
        tag, size = struct.unpack_from("<4sI", data, pos)
        pos += 8
        require(tag in (b"fmt ", b"data", b"fact", b"PAD ", b"JUNK") and tag not in chunks and
                size % 2 == 0 and size <= len(data) - pos, "Unexpected or incomplete chunk")
        chunks[tag] = data[pos:pos + size]
        pos += size
    fmt = chunks.get(b"fmt ", b"")
    expected = struct.pack("<HHIIHH", 3, channels, 48000, 48000 * channels * 4, channels * 4, 32)
    if channels == 1:  # Ardour writes mono sources as WAVE_FORMAT_EXTENSIBLE.
        expected = b"\xfe\xff" + expected[2:] + struct.pack("<HHI", 22, 32, 4)
        expected += bytes.fromhex("0300000000001000800000aa00389b71")
    require(fmt == expected and chunks.get(b"fact") == struct.pack("<I", frames), "Wrong Float32 format or length")
    pcm = chunks.get(b"data", b"")
    require(len(pcm) == frames * channels * 4, "Incomplete PCM")
    return pcm


def preflight(files):
    """Only bytes created by our own seed worker are eligible for this check."""
    raw = files[XML]
    require(b"<!" not in raw and b"\0" not in raw, "Unexpected XML declarations")
    doc = ET.fromstring(raw)
    require(doc.tag == "Session" and doc.get("name") == "Fixture" and doc.get("sample-rate") == "48000",
            "Wrong session")
    # Base64 of Ardour's default empty Lua session script table.
    require([e.text for e in doc.iter("Script")] == ["c2NyaXB0cyA9IHt9IA=="] and
            all(len(doc.findall(name)) == 1 and not len(doc.find(name))
                for name in ("ControlProtocols", "IOPlugins", "Bundles")),
            "Only the empty Ardour script and no I/O extensions are allowed")
    require([e.get("backend") for e in doc.iter("PortEngine")] == ["Dummy"], "Unexpected backend")
    for elem in doc.iter():
        require(elem.tag.lower() not in ("sidechain", "plugin", "insert", "send", "return"), "Unexpected routing")
        for key, value in elem.attrib.items():
            if (elem.tag, key) not in (("Port", "name"), ("Connection", "other")):
                require("/" not in value and "\\" not in value and ".." not in value, "External path")
    sources = list(doc.iter("Source"))
    require(len(sources) == 2 and {s.get("name") for s in sources} == set(TAKES), "External source")
    ids = {s.get("name"): s.get("id") for s in sources}
    require(len(set(ids.values())) == 2 and all(s.get("type") == "audio" and not s.get("origin") and
            s.get("channel") == "0" and not s.get("flags") and s.get("id", "").isdigit() for s in sources),
            "Invalid source")
    for name in TAKES:
        wave_pcm(files[f"{AUDIO}/{name}"], 8192, 1)
    expected = {"Master": ["polarity", "trim", "amp", "main-outs", "meter"],
                "Speaker": ["diskwriter", "diskreader", "triggerbox", "polarity", "trim", "amp", "meter", "main-outs"]}
    routes = list(doc.iter("Route"))
    require(len(routes) == 2 and {r.get("name") for r in routes} == set(expected), "Unexpected routes")
    for route in routes:
        name = route.get("name")
        require([p.get("type") for p in route.iter("Processor")] == expected[name], "Unapproved processor")
        ports = {f"{name}/audio_{direction} {c}": [] for direction in ("in", "out") for c in (1, 2)}
        for c in (1, 2):
            if name == "Speaker":
                ports[f"Speaker/audio_out {c}"] = [f"Master/audio_in {c}"]
            else:
                ports[f"Master/audio_in {c}"] = [f"Speaker/audio_out {c}"]
        actual = list(route.iter("Port"))
        require(len(actual) == 4 and {p.get("name"): [v.get("other") for v in p.iter("Connection")]
                                     for p in actual} == ports, "Unapproved channel routing")
    require(len(list(doc.iter("Processor"))) == 13 and len(list(doc.iter("Connection"))) == 4,
            "Unapproved routing outside the track")
    playlists = list(doc.iter("Playlist"))
    regions = doc.findall("Playlists/Playlist/Region")
    require(len(playlists) == 1 and len(regions) == 500 and len(list(doc.iter("Region"))) == 500,
            "Incomplete session")
    pos = 13
    for i, region in enumerate(regions):
        require(region.get("channels") == "2" and region.get("start") == f"a{7 * i * TICKS}" and
                region.get("length") == f"a{211 * TICKS}@a{pos * TICKS}" and
                all(region.get(f"{kind}-{c}") == ids[take] for c, take in enumerate(TAKES)
                    for kind in ("source", "master-source")), "Unexpected clip or source reference")
        pos += 211 + (0 if i % 3 else 79)
    require(pos == END, "Wrong playlist length")


def clone(files, target):
    """Only the native snapshot and the two internal WAVs cross the boundary."""
    target.mkdir(mode=0o700)
    (target / AUDIO).mkdir(parents=True)
    for name in FILES:
        write_new(target / name, files[name])
    copied = snapshot(target)
    require(all(copied[name] == files[name] for name in FILES), "Copy mismatch")


def publish_in(folder, wav, frames, reference):
    """No replacement or cross-filesystem rename. Always clean an owned staging file."""
    require(wave_pcm(wav, frames, 2) == reference, "Native PCM mismatch")
    part = folder / ".staging"
    final = folder / "frozen.wav"
    with directory(folder) as parent:
        fd = os.open(part.name, os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_WRONLY, 0o600, dir_fd=parent)
        try:
            require(os.write(fd, wav) == len(wav), "Short output write")
            os.fsync(fd)
            require(read_file(part) == wav and
                    os.path.samestat(os.fstat(fd), os.stat(part.name, dir_fd=parent, follow_symlinks=False)),
                    "Staging readback differs")
            os.link(part.name, final.name, src_dir_fd=parent, dst_dir_fd=parent, follow_symlinks=False)
        finally:
            os.close(fd)
            os.unlink(part.name, dir_fd=parent)
    return final


def publish(wav, frames, reference):
    folder = Path(tempfile.mkdtemp(prefix="d5-result-", dir="/tmp"))
    try:
        return publish_in(folder, wav, frames, reference)
    except BaseException:
        with contextlib.suppress(OSError):
            folder.rmdir()
        raise
