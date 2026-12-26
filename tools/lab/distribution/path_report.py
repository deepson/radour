#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Locate release audit markers in ELF sections without loading code or printing embedded paths."""
import argparse
from bisect import bisect_right
from collections import Counter
import json
import mmap
import os
from pathlib import Path
import re
import stat
import struct
import sys


# Match the byte checks in distribution/audit.py, including non-NUL-terminated strings.
HOME = (b"/home/", b"/Users/", b"C:\\Users\\", b"/run/user/", b"/root/.config/", b"%2Fhome%2F")
SYSTEM = (b"/usr/share/calf", b"/usr/lib/ardour")
MARKERS = re.compile(b"|".join(map(re.escape, HOME + SYSTEM)))
SECTION = re.compile(rb"\.(?:[z]?debug(?:_[a-z0-9_]+)?|rodata(?:\.str[0-9.]+)?|data(?:\.rel\.ro)?|"
                     rb"dynstr|strtab|shstrtab|interp|comment|GCC\.command\.line|text|dynamic)")
HINTS = {
    "rust_registry": "Rebuild Rust dependencies with --remap-path-prefix for the registry source root.",
    "rust_source": "Check rustc --remap-path-prefix for the source and build directories.",
    "config_prefix": "Check Install prefix in Waf-generated config_text.cc.",
    "config_flags": "Map build roots in the diagnostic copy of C, C++ and linker flags in config_text.cc.",
    "locale_dir": "Inspect LOCALEDIR / GTK_LOCALEDIR and the configured installation prefix.",
    "module_dir": "Inspect SUIL_MODULE_DIR / GTK_LIBDIR and the configured installation prefix.",
    "calf_assets": "Check the Calf data directory and packaged soundfonts.",
    "debug": "Check DWARF compilation directories and source names; try -fdebug-prefix-map or -ffile-prefix-map.",
    "source": "Inspect __FILE__ and source-location macros; try -ffile-prefix-map for C and C++.",
    "link_search": "Check linker -rpath and the install step; inspect DT_RPATH/DT_RUNPATH.",
    "dynamic_string": "Inspect dynamic strings and DT_NEEDED; section alone does not establish an RPATH.",
    "command_line": "Check recorded compiler command lines, including prefix map arguments.",
    "literal": "Inspect generated source, configured constants and string literals.",
    "unclassified": "Inspect the byte offset locally; no origin inferred.",
}


def check(condition):
    if not condition:
        raise ValueError("invalid ELF layout")


def layout(data):
    """Return file-backed ELF sections and dynamic search strings (ELF32/64, both endians)."""
    check(len(data) >= 16 and data[4] in (1, 2) and data[5] in (1, 2) and data[6] == 1)
    wide = data[4] == 2
    endian = "<" if data[5] == 1 else ">"
    header = struct.Struct(endian + ("HHIQQQIHHHHHH" if wide else "HHIIIIIHHHHHH"))
    section = struct.Struct(endian + ("IIQQQQIIQQ" if wide else "IIIIIIIIII"))
    dynamic = struct.Struct(endian + ("qQ" if wide else "iI"))
    fields = header.unpack_from(data, 16)
    offset = fields[5]
    width, count, names = fields[-3:]
    if not offset:
        check(not count and not names)
        return [], [], ["no_section_table"]
    check(width >= section.size)
    zero = section.unpack_from(data, offset)
    count = count or zero[5]
    if names == 0xffff:
        names = zero[6]
    check(0 <= names < count <= 131072 and offset + count * width <= len(data))
    rows = [section.unpack_from(data, offset + i * width) for i in range(count)]
    for _, kind, _, _, start, size, *_ in rows:
        if kind not in (0, 8):  # SHT_NULL and SHT_NOBITS have no bytes on disk.
            check(start + size <= len(data))
    if names:
        check(rows[names][1] == 3)
    table, length = rows[names][4:6]
    sections, search = [], []
    notes = set()
    if not names:
        notes.add("no_section_names")
    for index, (name, kind, flags, _, start, size, link, _, _, stride) in enumerate(rows):
        if kind in (0, 8) or not size:
            continue
        label = f"section#{index}"
        if names:
            check(name < length)
            raw = data[table + name:table + min(name + 96, length)].partition(b"\0")[0]
            if SECTION.fullmatch(raw):
                label = raw.decode("ascii")
            if raw.startswith(b".zdebug") or flags & 0x800:
                notes.add("compressed_sections_raw_only")
        sections.append((start, start + size, label))
        if kind != 6:  # SHT_DYNAMIC
            continue
        check(link < count and rows[link][1] == 3 and stride >= dynamic.size and not size % stride)
        strings, limit = rows[link][4:6]
        for pos in range(start, start + size, stride):
            tag, value = dynamic.unpack_from(data, pos)
            if tag == 0:
                break
            if tag in (15, 29):  # DT_RPATH, DT_RUNPATH
                check(value < limit)
                begin = strings + value
                end = data.find(b"\0", begin, strings + limit)
                check(end >= 0)
                search.append((begin, end))
    sections.sort()
    check(all(a[1] <= b[0] for a, b in zip(sections, sections[1:])))
    return sections, search, sorted(notes)


def cause(data, pos, section, search):
    if any(start <= pos < end for start, end in search):
        return "link_search"
    if section == ".dynstr":
        return "dynamic_string"
    if section.startswith((".debug", ".zdebug")):
        return "debug"
    if section == ".GCC.command.line":
        return "command_line"
    if not section.startswith((".rodata", ".data")):
        return "unclassified"
    before = data[max(0, pos - 2048):pos].rsplit(b"\0", 1)[-1].rsplit(b"\n", 1)[-1]
    after = data[pos:pos + 2048].partition(b"\0")[0].partition(b"\n")[0]
    if b"Install prefix: " in before:
        return "config_prefix"
    if b"compiler flags: " in before or b"Linker flags: " in before:
        return "config_flags"
    if b"/registry/src/" in after:
        return "rust_registry"
    if b"/usr/share/calf" in after:
        return "calf_assets"
    if re.search(rb"/share/ardour\d+/loca(?:le)?(?:/|$)", after):
        return "locale_dir"
    if re.search(rb"/lib(?:64)?/ardour\d+(?:/|$)", after):
        return "module_dir"
    if re.search(rb"\.rs\b", after):
        return "rust_source"
    if re.search(rb"\.(?:c|cc|cpp|cxx|h|hh|hpp)\b", after):
        return "source"
    return "literal"


def markers(data, search, prefixes):
    # Adjacent components can share a separator, e.g. /home/home/user.
    pos = 0
    while match := MARKERS.search(data, pos):
        pos = match.start() + 1
        yield match.start(), "home_reference" if match.group() in HOME else "embedded_system_path"
    for start, end in search:
        # Absolute components, even if they have no home marker.
        while start < end:
            if data[start] == ord("/"):
                yield start, "absolute_rpath"
            sep = data.find(b":", start, end)
            if sep < 0:
                break
            start = sep + 1
    for i, prefix in enumerate(prefixes):
        pos = data.find(prefix)
        while pos >= 0:
            yield pos, f"prefix#{i + 1}"
            pos = data.find(prefix, pos + 1)


def inspect(data, prefixes):
    try:
        sections, search, notes = layout(data)
    except (ValueError, struct.error):
        # Keep raw audit matches visible even for damaged headers.
        sections, search, notes = [], [], ["invalid_elf"]
    starts = [s[0] for s in sections]
    groups = {}
    for pos, rule in markers(data, search, prefixes):
        index = bisect_right(starts, pos) - 1
        label = sections[index][2] if index >= 0 and pos < sections[index][1] else "unmapped"
        reason = cause(data, pos, label, search)
        group = groups.setdefault((rule, label, reason), dict(
            rule=rule, section=label, cause=reason, count=0, offsets=[]))
        group["count"] += 1
        if len(group["offsets"]) < 4:
            group["offsets"].append(pos)
    return list(groups.values()), notes


def inputs(path):
    if stat.S_ISREG(path.lstat().st_mode):
        yield path.name, os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        return
    # Only the explicitly selected directory may be an alias. Keep ignoring
    # every link encountered inside it, including links to external directories.
    if path.is_symlink():
        path = path.resolve(strict=True)
    if not stat.S_ISDIR(path.lstat().st_mode):
        raise ValueError("expected physical file or directory")

    def fail(error):
        raise error

    for folder, dirs, files, parent in os.fwalk(path, follow_symlinks=False, onerror=fail):
        dirs.sort()
        for name in sorted(files):
            if stat.S_ISREG(os.stat(name, dir_fd=parent, follow_symlinks=False).st_mode):
                yield str((Path(folder) / name).relative_to(path)), os.open(
                    name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)


def report(path, prefixes=()):
    totals, reasons = Counter(), Counter()
    files, errors = [], []
    count = 0
    for name, fd in inputs(path):
        with os.fdopen(fd, "rb") as stream:
            if not stat.S_ISREG(os.fstat(fd).st_mode) or stream.read(4) != b"\x7fELF":
                continue
            count += 1
            with mmap.mmap(fd, 0, access=mmap.ACCESS_READ) as data:
                groups, notes = inspect(data, prefixes)
        if "invalid_elf" in notes:
            errors.append(name)
        for group in groups:
            totals[group["rule"]] += group["count"]
            reasons[group["cause"]] += group["count"]
        if groups or notes:
            files.append(dict(file=name, matches=groups, notes=notes))
    if errors or not count:
        status = 2
    else:
        status = int(any(rule != "embedded_system_path" for rule in totals))
    return dict(schema=1, elf_files=count, files=files, rule_counts=dict(totals),
                cause_counts=dict(reasons), hints={k: HINTS[k] for k in sorted(reasons)}, status=status)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("path", nargs="?", type=Path, help="regular ELF file or selected directory (may be a symlink)")
    target.add_argument("--studio", type=Path, help="assembled directory")
    parser.add_argument("--prefix", action="append", default=[], help="additional absolute byte prefix (repeatable)")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if any(not p.startswith("/") or p == "/" for p in args.prefix):
        parser.error("--prefix requires an absolute path other than /")
    try:
        result = report(args.studio or args.path, [os.fsencode(p) for p in args.prefix])
    except (OSError, ValueError, OverflowError, RuntimeError) as error:
        parser.exit(2, f"Cannot inspect input ({type(error).__name__})\n")
    if args.json:
        print(json.dumps(result, indent=2, sort_keys=True, ensure_ascii=False))
    else:
        print("ELF files:", result["elf_files"], "matches:", result["rule_counts"])
        for entry in result["files"]:
            print(json.dumps(entry["file"], ensure_ascii=False), *entry["notes"])
            for hit in entry["matches"]:
                print(" ", hit["rule"], hit["section"], hit["cause"], hit["count"],
                      *[hex(n) for n in hit["offsets"]])
        for cause_name, hint in result["hints"].items():
            print(cause_name, "-", hint)
    return result["status"]


if __name__ == "__main__":
    sys.exit(main())
