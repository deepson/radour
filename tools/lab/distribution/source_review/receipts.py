# SPDX-License-Identifier: GPL-3.0-or-later
"""Read pinned package files as data. Never source recipes or run maintainer scripts."""
import gzip
import hashlib
import io
import json
from pathlib import PurePosixPath
import re
import tarfile

from source_review.prepare import DATA, clean, digest, require, sha


def field(text, key, separator=" = "):
    values = [line.split(separator, 1)[1] for line in text.splitlines() if line.startswith(key + separator)]
    require(len(values) == 1, f"Missing or ambiguous field {key}")
    return values[0]


def arch_receipts(base, cache, source, archives):
    docs = base / "evidence" / DATA
    runtime = json.loads((docs / "runtime.json").read_bytes())
    lv2 = json.loads((docs / "lv2.json").read_bytes())
    checks = {
        "wine-staging": ("runtime/wine/", "usr/"),
        "eq10q": ("lib/lv2/sapistaEQv2.lv2/", "usr/lib/lv2/sapistaEQv2.lv2/"),
        "lsp-plugins": ("lib/lv2/lsp-plugins.lv2/", "usr/lib/lv2/lsp-plugins.lv2/"),
    }
    result = {}
    for package in archives:
        # Requires Python 3.14+ zstd support, no fallback to executing packages.
        with tarfile.open(cache / package, "r:zst") as tar:
            build = tar.extractfile(".BUILDINFO").read().decode()
            name, version = field(build, "pkgbase"), field(build, "pkgver")
            require(f"{field(build, 'pkgname')}-{version}-x86_64.pkg.tar.zst" == package,
                    "Unexpected Arch identity")
            require(name in checks and name not in result, "Unknown or duplicate Arch package")
            recipe = digest(source / (name + ".PKGBUILD"))
            require(field(build, "pkgbuild_sha256sum") == recipe, "Wrong Arch recipe")
            old, new = checks[name]
            wanted = {p.replace(old, new, 1): m["sha256"]
                      for p, m in (runtime["files"] | lv2["files"]).items() if p.startswith(old)}
            if name == "eq10q":
                for path, change in lv2["bundles"]["sapistaEQv2.lv2"]["ttl_edits"].items():
                    wanted[new + path] = change["original_sha256"]
            aliases = 0
            for path, expected in wanted.items():
                member = tar.getmember(path)
                if member.issym():
                    require(name == "wine-staging" and member.linkname == "wine"
                            and PurePosixPath(path).parent == PurePosixPath("usr/bin"), "Unexpected Arch link")
                    member = tar.getmember("usr/bin/wine")
                    aliases += 1
                require(member.isfile() and sha(tar.extractfile(member).read()) == expected,
                        f"Unexpected Arch payload {path}")
            result[name] = {"version": version, "payload_count": len(wanted), "links": aliases,
                            "pkgbuild_sha256": recipe}
    require(set(result) == set(checks), "Missing Arch package")
    return result


def ar_members(raw):
    require(raw.startswith(b"!<arch>\n"), "Expected ar container")
    parts, offset = {}, 8
    while offset < len(raw):
        header = raw[offset:offset + 60]
        require(header[58:] == b"`\n", "Unknown ar format")
        name, size = header[:16].decode().strip().rstrip("/"), int(header[48:58])
        offset += 60
        require(name not in parts and size >= 0 and offset + size <= len(raw), "Malformed ar member")
        parts[name] = raw[offset:offset + size]
        offset += size + size % 2
    require(parts.get("debian-binary") == b"2.0\n", "Wrong Debian version")
    return parts


def debian(base, source, deb):
    parts = ar_members(deb.read_bytes())
    with tarfile.open(fileobj=io.BytesIO(parts["control.tar.xz"]), mode="r:xz") as tar:
        control = tar.extractfile("./control").read().decode()
    dsc = (source / "gtkmm2.4_2.24.5-6.dsc").read_text()
    for key in ("Version", "Source"):
        require(field(dsc, key, ": ") == field(control, key, ": "), "Debian source identity mismatch")
    require(field(control, "Package", ": ") in field(dsc, "Binary", ": ").split(", "), "Wrong binary")
    files = dsc.split("Checksums-Sha256:\n")[1].split("Files:\n")[0].splitlines()
    require(len(files) == 2, "Unexpected number of Debian source members")
    for line in files:
        expected, size, name = line.split()
        path = source / clean(name)
        require(int(size) == path.stat().st_size and digest(path) == expected, "Debian source mismatch")
    overlay = json.loads((base / "evidence" / DATA / "editors/eq10q/overlay.json").read_bytes())
    libs = {PurePosixPath(p).name: v for p, v in overlay["files"].items() if "/gui/private/" in p}
    require(len(libs) == 2, "Missing private GTKmm libraries")
    with tarfile.open(fileobj=io.BytesIO(parts["data.tar.xz"]), mode="r:xz") as tar:
        for lib, expected in libs.items():
            member = tar.getmember("./usr/lib/x86_64-linux-gnu/" + lib + ".1.0")
            require(member.isfile() and sha(tar.extractfile(member).read()) == expected, "Wrong GTKmm library")
    return {"version": field(control, "Version", ": "), "source_members": len(files), "private_libraries": libs,
            "signature_checked": False}


def stripped_header(raw, prefix):
    """Match git archive's ustar path/prefix split for the two pinned source trees."""
    header = bytearray(raw)
    require(len(header) == 512 and header[156:157] in (b"0", b"5"), "Unexpected Wine tar record")
    folder = header[345:500].rstrip(b"\0")
    name = (folder + b"/" if folder else b"") + header[:100].rstrip(b"\0")
    require(name.startswith(prefix) and len(name) > len(prefix), "Unexpected Git prefix")
    name = name[len(prefix):]
    clean(name.decode())
    pos = 0 if len(name) <= 100 else name.rindex(b"/", 0, min(len(name) - 1, 156)) + 1
    require(pos <= 156 and len(name) - pos <= 100, "Unsupported path")
    header[:100] = name[pos:].ljust(100, b"\0")
    header[345:500] = name[:max(pos - 1, 0)].ljust(155, b"\0")
    header[148:156] = b" " * 8
    header[148:156] = b"%07o\0" % sum(header)
    return bytes(header)


def git_archive_sha512(path):
    """Reconstruct makepkg's uncompressed git archive stream (no codeload directory)."""
    with gzip.open(path, "rb") as stream:
        global_header = stream.read(1024)
        match = re.fullmatch(rb"52 comment=([a-f0-9]{40})\n", global_header[512:].rstrip(b"\0"))
        require(match and global_header[156:157] == b"g", "Unexpected Git PAX header")
        state = hashlib.sha512(global_header)
        root = stream.read(512)
        prefix = root[:100].rstrip(b"\0")
        require(root[156:157] == b"5" and prefix.endswith(b"/"), "Expected codeload folder")
        total = 1024
        while True:
            raw = stream.read(512)
            if raw == bytes(512):
                break
            state.update(stripped_header(raw, prefix))
            size = 512 * ((int(raw[124:135], 8) + 511) // 512)
            require(size <= 32 * 1024**2, "Oversized Git member")
            data = stream.read(size)
            require(len(data) == size, "Truncated Git archive")
            state.update(data)
            total += 512 + size
        tail = stream.read(10241)
        require(512 <= len(tail) <= 10240 and not any(tail), "Bad Git end marker")
        state.update(bytes(1024 + (-(total + 1024)) % 10240))
        return state.hexdigest(), match.group(1).decode()


def checksums(text, label):
    values = text.split("\n" + label + "=(", 1)[1].split(")", 1)[0].split()
    require(all(re.fullmatch(r"'[0-9a-f]{128}'", v) for v in values), "Unknown checksum declaration")
    return [v[1:-1] for v in values]


def recipe_sources(source):
    inputs = {
        "wine-staging": ["wine-11.22.tar.gz", "wine-staging-11.22.tar.gz",
                         "30-win32-aliases.conf", "wine-binfmt.conf"],
        "eq10q": ["eq10q-2.2.tar.gz", "eq10q-2.2-replace_pow10.patch", "eq10q-2.2-lv2.patch",
                  "eq10q-2.2-cmakelists.patch"],
        "lsp-plugins": ["lsp-plugins-src-1.2.37.tar.gz"],
    }
    commits = {}
    for package, files in inputs.items():
        text = (source / (package + ".PKGBUILD")).read_text()
        expected = checksums(text, "sha512sums")
        b2 = None if package == "wine-staging" else checksums(text, "b2sums")
        require(len(expected) == len(files) and (b2 is None or len(files) == len(b2)), "Source list mismatch")
        for idx, name in enumerate(files):
            path = source / name
            if package == "wine-staging" and idx < 2:
                actual, commits[name] = git_archive_sha512(path)
            else:
                with path.open("rb") as stream:
                    actual = hashlib.file_digest(stream, "sha512").hexdigest()
            require(actual == expected[idx], f"SHA512 mismatch for {name}")
            if b2:
                with path.open("rb") as stream:
                    require(hashlib.file_digest(stream, "blake2b").hexdigest() == b2[idx], "BLAKE2b mismatch")
    with tarfile.open(source / "wine-staging-11.22.tar.gz") as tar:
        upstream = tar.extractfile("wine-staging-11.22/staging/upstream-commit").read().decode().strip()
        require(upstream == commits["wine-11.22.tar.gz"], "Wine upstream mismatch")
    return {"wine_git_commits": commits, "arch_inputs": inputs, "wine_signature_checked": False}


def lsp_uris(base, source):
    lv2 = json.loads((base / "evidence" / DATA / "lv2.json").read_bytes())
    uris = lv2["bundles"]["lsp-plugins.lv2"]["plugins"]
    found = {}
    with tarfile.open(source / "lsp-plugins-src-1.2.37.tar.gz", "r|gz") as tar:
        for entry in tar:
            if entry.isfile() and "/meta/" in entry.name and entry.name.endswith(".cpp"):
                metadata = tar.extractfile(entry).read()
                for suffix in re.findall(rb'LSP_LV2_URI\(\s*"([^"]+)"\s*\)', metadata):
                    uri = "http://lsp-plug.in/plugins/lv2/" + suffix.decode()
                    require(uri not in found, "Duplicate LSP descriptor")
                    found[uri] = entry.name
    require(set(found) == set(uris) and len(found) == 198, "LSP descriptor coverage mismatch")
    return found
