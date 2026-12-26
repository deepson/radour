#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage a relocatable Linux x86-64 plugin runtime. Never run the payload."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile

PACKAGES = {
    "wine": ("wine-staging", "wine"),
    "yabridge": ("yabridge",),
    "dxvk": ("dxvk-bin", "dxvk"),
    "vkd3d-proton": ("vkd3d-proton-bin", "vkd3d-proton"),
}
UPSTREAM = {
    "wine": "https://gitlab.winehq.org/wine/wine",
    "yabridge": "https://github.com/robbert-vdh/yabridge",
    "dxvk": "https://github.com/doitsujin/dxvk",
    "vkd3d-proton": "https://github.com/HansKristian-Work/vkd3d-proton",
}
DATA = Path("share/dawlab")
MANIFEST = DATA / "runtime.json"
CHECKSUM = DATA / "runtime.json.sha256"
CACHE = Path("/var/cache/pacman/pkg")
WINE_BINS = set("wine wine64 wineserver wineboot winecfg wineconsole winepath winedbg winefile "
                "wine-preloader wine64-preloader msiexec regedit regsvr32".split())
BRIDGES = {f"libyabridge-{prefix}{kind}.so" for prefix in ("", "chainloader-")
           for kind in ("vst2", "vst3", "clap")}
HOSTS = {"yabridge-host.exe", "yabridge-host.exe.so", "yabridge-host-32.exe",
         "yabridge-host-32.exe.so", "yabridgectl"}
ENV = {"LC_ALL": "C", "PATH": "/usr/bin:/bin"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    path.chmod(0o644)


def clean(path):
    p = PurePosixPath(path)
    require(p.parts and not p.is_absolute() and ".." not in p.parts
            and not any(ord(c) < 32 or c == "\\" for c in str(p)), f"unsafe path: {path!r}")
    return p


def mapped(name, rel):
    """Only runtime files. No installers, package hooks, prefixes or SDK archives."""
    path = str(clean(rel))
    leaf = rel.name
    if name == "wine":
        if path.startswith("bin/") and leaf in WINE_BINS and len(rel.parts) == 2:
            return path
        if re.match(r"lib(?:64|/x86_64-linux-gnu)?/wine/", path) and not path.endswith((".a", ".o", ".h")):
            return path
        if re.match(r"share/wine/(fonts/|nls/|winmd/|wine\.inf$)", path):
            return path
    elif name == "yabridge":
        if (len(rel.parts) == 1 or str(rel.parent) in ("bin", "lib", "lib/yabridge")) and leaf in BRIDGES | HOSTS:
            return leaf
    elif re.fullmatch(r"(x64|x32|x86)/[a-zA-Z0-9._+-]+\.dll", path):
        return path


def put(stream, dest, mode):
    dest.parent.mkdir(parents=True, exist_ok=True)
    with dest.open("xb") as out:
        shutil.copyfileobj(stream, out, 1024 * 1024)
    dest.chmod(0o755 if mode & 0o111 else 0o644)


def copy_file(src, dest, base):
    # Materialize private aliases (e.g. bin/wineboot -> wine) without retaining
    # a link into the input tree. Never follow an external or special file.
    real = src.resolve(strict=True)
    require(real.is_relative_to(base.resolve()) and real.is_file(), f"unsafe input: {src}")
    with real.open("rb") as stream:
        put(stream, dest, real.stat().st_mode)


def license_file(rel):
    return bool(re.fullmatch(r"(?:LICENSES?/)?(?:COPYING|LICEN[CS]E|NOTICE|COPYRIGHT)(?:[._-].*)?",
                             str(rel), re.I))


def installed(pkg):
    if not shutil.which("pacman", path=ENV["PATH"]):
        return None
    proc = subprocess.run(["pacman", "-Qi", pkg], env=ENV, capture_output=True, text=True)
    if proc.returncode:
        require("was not found" in proc.stderr, proc.stderr.strip())
        return None
    # pacman wraps long dependency lists with indentation.
    info = dict(re.findall(r"^([^\n:]+?) +: (.*)$", re.sub(r"\n +", " ", proc.stdout), re.M))
    paths = subprocess.check_output(["pacman", "-Qlq", pkg], env=ENV, text=True).splitlines()
    meta = dict(package=pkg, version=info["Version"], origin="pacman",
                licenses=info["Licenses"].split(), dependencies=info["Depends On"].split(),
                upstream=info["URL"])
    return meta, [Path(p) for p in paths if not p.endswith("/")]


def install_files(name, pkg, meta, files, dest, docs):
    base = Path("/usr")
    for src in files:
        if not src.is_relative_to(base):
            continue
        rel = src.relative_to(base)
        license_dir = base / "share/licenses" / pkg
        if src.is_relative_to(license_dir):
            copy_file(src, docs / clean(src.relative_to(license_dir)), base)
            continue
        if name in ("dxvk", "vkd3d-proton"):
            if not src.is_relative_to(base / "share" / name):
                continue
            rel = src.relative_to(base / "share" / name)
        target = mapped(name, rel)
        if target:
            copy_file(src, dest / target, base)
    if name == "yabridge":
        ctl = installed("yabridgectl")
        if ctl and ctl[0]["version"] == meta["version"] and Path("/usr/bin/yabridgectl") in ctl[1]:
            copy_file(Path("/usr/bin/yabridgectl"), dest / "yabridgectl", base)
            meta["utility"] = "yabridgectl=" + meta["version"]


def spdx_notices(meta, docs):
    base = Path("/usr")
    for spdx in meta["licenses"]:
        if re.fullmatch(r"[A-Za-z0-9.+-]+", spdx):
            license_path = base / "share/licenses/spdx" / (spdx + ".txt")
            if license_path.is_file() and not (docs / license_path.name).exists():
                copy_file(license_path, docs / license_path.name, base)


def cache_package(name, cache):
    # Use one complete package, never mix files from multiple cached versions.
    for pkg in PACKAGES[name]:
        options = []
        for path in cache.glob(pkg + "-*.pkg.tar.*"):
            m = re.fullmatch(re.escape(pkg) + r"-(\d[^-]*)-([^-]+)-(?:x86_64|any)\.pkg\.tar\.(?:zst|xz|gz)", path.name)
            if m:
                options.append((m[1] + "-" + m[2], path))
        if options:
            best = sorted(options)[0]
            for option in sorted(options)[1:]:
                if int(subprocess.check_output(["vercmp", option[0], best[0]], env=ENV)) > 0:
                    best = option
            return pkg, best[0], best[1]


def unpack(name, cached, dest, docs):
    pkg, version, path = cached
    require(not path.is_symlink() and path.is_file(), "not a regular package")
    fields, links = {}, {}
    # Stream allowed files ourselves. tar.extractall would also create links,
    # devices, install scripts and unrelated files in the output.
    with tarfile.open(path, "r|*") as archive:
        for member in archive:
            if member.isdir():
                continue
            rel = clean(member.name)
            if str(rel) == ".PKGINFO":
                require(member.isfile() and member.size < 1024 * 1024, "bad .PKGINFO")
                for line in archive.extractfile(member).read().decode().splitlines():
                    key, sep, value = line.partition(" = ")
                    if sep:
                        fields.setdefault(key, []).append(value)
                continue
            prefix = PurePosixPath("usr/share", name) if name in ("dxvk", "vkd3d-proton") else PurePosixPath("usr")
            notices = PurePosixPath("usr/share/licenses", pkg)
            if rel.is_relative_to(notices):
                target = docs / clean(rel.relative_to(notices))
            elif rel.is_relative_to(prefix) and (out := mapped(name, rel.relative_to(prefix))):
                target = dest / out
            else:
                continue
            if member.issym():
                require("/" not in member.linkname, f"external link in {path.name}")
                links[target] = target.parent / clean(member.linkname)
            else:
                require(member.isfile(), f"unsupported entry {rel}")
                put(archive.extractfile(member), target, member.mode)
    for target, source in links.items():
        copy_file(source, target, target.parent)
    require(fields.get("pkgname") == [pkg] and fields.get("pkgver") == [version]
            and fields.get("arch") in (["x86_64"], ["any"]), "package identity mismatch")
    return dict(package=pkg, version=version, origin="pacman-cache", archive=path.name,
                archive_sha256=digest(path), licenses=fields.get("license", []),
                dependencies=fields.get("depend", []), upstream=fields.get("url", [UPSTREAM[name]])[0])


def local(name, base, version, dest, docs):
    base = base.resolve(strict=True)
    require(base.is_dir(), f"not a directory: {base}")
    marker = base / "VERSION"
    if marker.is_file():
        require(not marker.is_symlink() and marker.stat().st_size <= 256, "unsafe VERSION")
        value = marker.read_text().strip()
        require(not version or version == value, f"{name}: conflicting versions")
        version = value
    require(version, f"{name}: supply VERSION or --version {name}=...")
    for src in sorted(base.rglob("*")):
        if src.is_symlink():
            require(src.resolve(strict=True).is_relative_to(base) and src.is_file(), f"unsafe link {src}")
        if src.is_dir():
            continue
        rel = src.relative_to(base)
        if license_file(rel) or rel.parts[0] == "LICENSES":
            copy_file(src, docs / clean(rel), base)
        elif target := mapped(name, rel):
            copy_file(src, dest / target, base)
    return dict(package=name, origin="directory", version=version, upstream=UPSTREAM[name],
                licenses=[], dependencies=[])


def pe(path, bits, external=False):
    with path.open("rb") as stream:
        dos = stream.read(128)
        require(dos.startswith(b"MZ") and len(dos) >= 64, f"invalid DOS header: {path}")
        stream.seek(struct.unpack_from("<I", dos, 60)[0])
        header = stream.read(26)
    cpu, magic = (0x8664, 0x20b) if bits == 64 else (0x14c, 0x10b)
    require(len(header) == 26 and header[:4] == b"PE\0\0" and struct.unpack_from("<H", header, 4)[0] == cpu
            and struct.unpack_from("<H", header, 24)[0] == magic, f"expected PE{bits}: {path}")
    sections = struct.unpack_from("<H", header, 6)[0]
    opt_size = struct.unpack_from("<H", header, 20)[0]
    require(0 < sections <= 96 and opt_size >= 2, f"invalid section table: {path}")
    with path.open("rb") as stream:
        stream.seek(struct.unpack_from("<I", dos, 60)[0] + 24 + opt_size)
        size = path.stat().st_size
        for _ in range(sections):
            entry = stream.read(40)
            require(len(entry) == 40, f"truncated section table: {path}")
            length, offset = struct.unpack_from("<II", entry, 16)
            require(length + offset <= size, f"truncated section: {path}")
    if path.suffix == ".dll":
        require(struct.unpack_from("<H", header, 22)[0] & 0x2000, f"not a DLL: {path}")
    if external:
        require(b"Wine builtin DLL" not in dos, f"Wine builtin cannot replace {path.name}")


def elf(path):
    with path.open("rb") as f:
        header = f.read(20)
    require(header.startswith(b"\x7fELF\x02\x01") and header[18:20] == b">\0", f"expected x86-64 ELF: {path}")
    # No ldd: only examine headers and dynamic tags, never invoke a loader.
    output = subprocess.check_output(["readelf", "-W", "-l", "-d", "-V", path], env=ENV, text=True)
    needed = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", output)
    require(all(re.fullmatch(r"[a-zA-Z0-9._+-]+", lib) for lib in needed), f"nonportable DT_NEEDED in {path}")
    for value in re.findall(r"\((?:RUNPATH|RPATH)\).*?\[([^\]]*)\]", output):
        require(all(p.startswith(("$ORIGIN", "${ORIGIN}")) for p in value.split(":")), f"fixed rpath: {path}")
    versions = re.findall(r"Name: ((?:GLIBC|GLIBCXX|CXXABI)_[0-9.]+)", output)
    return set(needed), set(versions)


def mandatory(base, files):
    for rel in files:
        p = base / rel
        require(p.is_file() and p.stat().st_size, f"required file missing or empty: {p}")


def executable(path):
    require(path.is_file() and path.stat().st_mode & 0o111, f"missing executable: {path}")


def analyze(name, base, version):
    require(re.fullmatch(r"[vV]?[0-9][0-9a-zA-Z._:+~-]*", version), f"bad version for {name}")
    bits, needed, versions, native = [64], set(), set(), []
    release = version.split(":")[-1].lstrip("vV").split("-")[0]
    if name == "wine":
        executable(base / "bin/wine")
        executable(base / "bin/wineserver")
        mandatory(base, ["share/wine/wine.inf", "share/wine/nls/c_1252.nls"])
        roots = [base / d for d in ("lib/wine", "lib64/wine", "lib/x86_64-linux-gnu/wine")
                 if (base / d / "x86_64-unix/ntdll.so").is_file()]
        require(len(roots) == 1, "expected a single Wine x86_64-unix/ntdll.so")
        root = roots[0]
        mandatory(root, ["x86_64-unix/win32u.so", "x86_64-unix/winevulkan.so"])
        drivers = [d for d in ("winex11", "winewayland")
                   if (root / "x86_64-unix" / (d + ".so")).is_file()
                   and (root / "x86_64-windows" / (d + ".drv")).is_file()]
        require(drivers, "Wine has no paired X11 or Wayland driver")
        if (root / "i386-windows").exists():
            bits.append(32)
        for width in bits:
            folder = root / ("x86_64-windows" if width == 64 else "i386-windows")
            for file in ("ntdll.dll", "kernel32.dll", "kernelbase.dll", "user32.dll", "wineboot.exe", "winevulkan.dll"):
                if width == 32 and file == "wineboot.exe":
                    continue
                pe(folder / file, width)
        native = list((base / "bin").iterdir()) + list((root / "x86_64-unix").glob("*.so"))
        for loader in ("wine", "wine-preloader"):
            if (root / "x86_64-unix" / loader).exists():
                native.append(root / "x86_64-unix" / loader)
        marker = re.search(rb"\x00wine-(\d+\.\d+(?:\.\d+)?)\b", (root / "x86_64-unix/ntdll.so").read_bytes())
        if marker:
            require(release == marker[1].decode(), "Wine version mismatch")
    elif name == "yabridge":
        mandatory(base, ["libyabridge-vst2.so", "libyabridge-vst3.so"])
        native = list(base.glob("*.so"))
        if (base / "yabridgectl").exists():
            executable(base / "yabridgectl")
            native.append(base / "yabridgectl")
        host = base / "yabridge-host.exe"
        executable(host)
        if host.read_bytes().startswith(b"#!"):
            mandatory(base, ["yabridge-host.exe.so"])
        else:
            pe(host, 64, True)
        for file in ("libyabridge-vst2.so", "yabridge-host.exe.so"):
            if (base / file).exists():
                matches = set(re.findall(rb"\x00(\d+\.\d+\.\d+)\x00", (base / file).read_bytes()))
                if len(matches) == 1:
                    require(release.encode() in matches, f"yabridge version mismatch: {file}")
        if (base / "yabridge-host-32.exe").exists():
            pe(base / "yabridge-host-32.exe", 32, True)
            bits.append(32)
    else:
        files = ("dxgi.dll", "d3d9.dll", "d3d10core.dll", "d3d11.dll") if name == "dxvk" else ("d3d12.dll", "d3d12core.dll")
        for arch in ("x64", "x32", "x86"):
            folder = base / arch
            if arch != "x64" and not folder.exists():
                continue
            if arch != "x64":
                bits.append(32)
            mandatory(folder, files)
            for dll in folder.glob("*.dll"):
                pe(dll, 64 if arch == "x64" else 32, True)
                if name == "dxvk":
                    matches = re.findall(rb"\x00v(\d+\.\d+(?:\.\d+)?)\x00", dll.read_bytes())
                    if matches:
                        require(release.encode() in matches, f"DXVK version mismatch: {dll.name}")
    for path in native:
        libs, tags = elf(path)
        needed.update(libs)
        versions.update(tags)
    if name == "wine":
        needed -= {p.name for p in native if p.suffix == ".so"}
    if name in ("dxvk", "vkd3d-proton"):
        needed.add("libvulkan.so.1")
    return dict(architectures=sorted(set(bits)), host_sonames=sorted(needed), abi_versions=sorted(versions))


def dependencies(components):
    required = {lib for entry in components.values() for lib in entry["host_sonames"]}
    roots = [Path(p) for p in ("/usr/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu")]
    missing = sorted(lib for lib in required if not any((d / lib).is_file() for d in roots))
    tags = {tag for entry in components.values() for tag in entry["abi_versions"]}
    for provider in ("libc.so.6", "libstdc++.so.6"):
        path = next((d / provider for d in roots if (d / provider).is_file()), None)
        if path and tags:
            text = subprocess.check_output(["readelf", "-W", "-V", path], env=ENV, text=True)
            tags.difference_update(re.findall(r"Name: ((?:GLIBC|GLIBCXX|CXXABI)_[0-9.]+)", text))
    return missing, sorted(tags)


def inventory(root):
    result = {}
    for folder in ("runtime", DATA / "notices", DATA / "sources"):
        for p in sorted((root / folder).rglob("*")):
            require(not p.is_symlink(), f"unexpected symlink: {p}")
            if p.is_dir():
                continue
            require(p.is_file(), f"unexpected special file: {p}")
            st = p.stat()
            result[str(clean(p.relative_to(root)))] = dict(size=st.st_size, mode=stat.S_IMODE(st.st_mode), sha256=digest(p))
    return result


def status(root, components):
    missing = sorted(PACKAGES.keys() - components.keys())
    materials = []
    for name in sorted(components):
        if not any(p.is_file() and p.stat().st_size and not p.name.upper().startswith(("NOTICE", "COPYRIGHT"))
                   for p in (root / DATA / "notices" / name).rglob("*")):
            materials.append(f"{name}:license")
        if not any(p.is_file() and p.stat().st_size for p in (root / DATA / "sources" / name).glob("*")):
            materials.append(f"{name}:source")
    absent, abi = dependencies(components)
    return dict(missing=missing, missing_materials=materials, missing_host_libraries=absent,
                missing_host_abi=abi, complete=not (missing or materials or absent or abi))


def check_status(report, partial):
    require(partial or report["complete"], "incomplete runtime: " + json.dumps(report, sort_keys=True))


def verify(root, partial):
    for sub in ("runtime", "share", DATA, DATA / "notices", DATA / "sources", MANIFEST, CHECKSUM):
        require(not (root / sub).is_symlink(), f"linked metadata or runtime: {sub}")
    require((root / CHECKSUM).is_file() and (root / MANIFEST).is_file(), "missing runtime manifest or checksum")
    require((root / CHECKSUM).read_text() == digest(root / MANIFEST) + "  runtime.json\n", "manifest SHA-256 mismatch")
    manifest = json.loads((root / MANIFEST).read_text(encoding="utf-8"))
    require(manifest["schema"] == 1 and manifest["platform"] == "linux-x86_64", "unsupported manifest")
    items = manifest["components"]
    require(set(items) <= PACKAGES.keys(), "unknown component")
    require({p.name for p in (root / "runtime").iterdir() if p.is_dir()} == set(items), "component directory mismatch")
    files = inventory(root)
    expected = manifest["files"]
    for path in sorted(files.keys() | expected.keys()):
        require(files.get(path) == expected.get(path), f"file inventory mismatch: {path}")
    for name, info in items.items():
        require(info["path"] == f"runtime/{name}", f"bad path: {name}")
        values = analyze(name, root / info["path"], info["version"])
        require(all(info[k] == v for k, v in values.items()), f"wrong component metadata: {name}")
    report = status(root, items)
    require(all(manifest[k] == v for k, v in report.items()), f"status changed: {report}")
    check_status(report, partial)
    return report


def assignment(values):
    result = {}
    for arg in values:
        name, sep, value = arg.partition("=")
        require(name in PACKAGES and sep and value and name not in result, f"invalid or repeated assignment: {arg}")
        result[name] = value
    return result


def material(path, folder, source):
    src = Path(path)
    require(src.is_file() and not src.is_symlink() and src.stat().st_size, f"invalid material: {src}")
    if source:
        require(".pkg.tar" not in src.name, "binary package is not source")
        code = False
        with tarfile.open(src, "r|*") as archive:
            for entry in archive:
                if entry.isfile() and entry.size:
                    clean(entry.name)
                    if entry.name.endswith((".c", ".cpp", ".cc", ".cxx", ".rs")):
                        code = True
        require(code, f"no source code in {src.name}")
    copy_file(src, folder / clean(src.name), src.parent)


def assemble(root, args):
    supplied = {key: getattr(args, key.replace("-", "_")) for key in PACKAGES}
    versions, sources, licenses = map(assignment, (args.version, args.source, args.license))
    require(all(supplied[key] for key in versions), "--version requires the corresponding directory")
    items = {}
    (root / "runtime").mkdir()
    for name in PACKAGES:
        dest, docs = root / "runtime" / name, root / DATA / "notices" / name
        if supplied[name]:
            meta = local(name, supplied[name], versions.get(name), dest, docs)
        else:
            package = None
            if not args.no_system:
                for pkg in PACKAGES[name]:
                    package = installed(pkg)
                    if package:
                        break
            if package:
                meta, files = package
                install_files(name, meta["package"], meta, files, dest, docs)
            elif (args.cache_dir or not args.no_system) and (cached := cache_package(name, args.cache_dir or CACHE)):
                meta = unpack(name, cached, dest, docs)
            else:
                continue
        if meta["origin"] != "directory":
            spdx_notices(meta, docs)
        if name in licenses:
            material(licenses[name], docs, False)
        if name in sources:
            material(sources[name], root / DATA / "sources" / name, True)
        meta.update(analyze(name, dest, meta["version"]))
        meta["path"] = f"runtime/{name}"
        items[name] = meta
    require((sources.keys() | licenses.keys()) <= items.keys(), "material supplied without matching component")
    report = status(root, items)
    check_status(report, args.allow_partial)
    limits = [
        "Static inventory only. Wine, plugins, GPU drivers and component compatibility have not been tested.",
        "Requires a compatible Linux x86-64 host ABI, graphics/audio stack and a Vulkan driver for D3D.",
        "Host libraries are not bundled. DT_NEEDED is direct only. Dynamic loading and driver support are not checked.",
        "No Gecko, Mono, prefixes or automatic activation. Review source versions, patches and notices before redistribution.",
    ]
    source_index = {key: dict(package=entry["package"], version=entry["version"], upstream=entry["upstream"],
                              archive=(str(DATA / "sources" / key / Path(sources[key]).name) if key in sources else None))
                    for key, entry in items.items()}
    write(root / DATA / "sources/SOURCES.json", json.dumps(source_index, indent=2, sort_keys=True) + "\n")
    notices = ["DAW Lab Linux runtime", ""]
    for key, entry in items.items():
        notices.extend([f"{key} / {entry['package']} {entry['version']}", entry["upstream"],
                        "Package license metadata: " + (", ".join(entry["licenses"]) or "not supplied"),
                        f"See notices/{key}/ and sources/{key}/ when included.", ""])
    if not report["complete"]:
        limits.insert(0, "Incomplete local development bundle. Do not distribute.")
        notices.append(json.dumps(report, sort_keys=True))
    write(root / DATA / "notices/NOTICE.txt", "\n".join(notices + limits) + "\n")
    manifest = dict(schema=1, platform="linux-x86_64", components=items, limitations=limits,
                    files=inventory(root), **report)
    write(root / MANIFEST, json.dumps(manifest, sort_keys=True, indent=2, ensure_ascii=False) + "\n")
    write(root / CHECKSUM, digest(root / MANIFEST) + "  runtime.json\n")
    return verify(root, args.allow_partial)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--out", type=Path, help="new directory under an existing parent")
    mode.add_argument("--verify", type=Path, help="verify an existing bundle without running it")
    parser.add_argument("--allow-partial", action="store_true", help="permit missing components or materials, never corrupt files")
    parser.add_argument("--no-system", action="store_true", help="disable installed packages and the default package cache")
    parser.add_argument("--cache-dir", type=Path, help="local pacman archive directory")
    for name in PACKAGES:
        parser.add_argument("--" + name, "--" + name + "-dir", type=Path, metavar="DIR",
                            help="component directory with VERSION, or specify --version")
    for flag, text in (("version", "version of an explicit directory"), ("license", "additional local license file"),
                       ("source", "corresponding local source tar archive")):
        parser.add_argument("--" + flag, action="append", default=[], metavar="COMPONENT=VALUE", help=text)
    args = parser.parse_args()
    if args.verify:
        if args.version or args.source or args.license or args.cache_dir or any(
                getattr(args, key.replace("-", "_")) for key in PACKAGES):
            parser.error("--verify cannot take build inputs")
        result = verify(args.verify, args.allow_partial)
    else:
        out = args.out.absolute()
        require(not os.path.lexists(out), f"destination already exists: {out}")
        for key in PACKAGES:
            base = getattr(args, key.replace("-", "_"))
            if base:
                require(not out.resolve().is_relative_to(base.resolve()), "output inside input")
        with tempfile.TemporaryDirectory(prefix=".dawlab-", dir=out.parent) as tmp:
            stage = Path(tmp)
            result = assemble(stage, args)
            # Exclusive mkdir prevents overwriting even a concurrently created empty destination.
            out.mkdir()
            for item in stage.iterdir():
                item.rename(out / item.name)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, tarfile.TarError, subprocess.SubprocessError) as exc:
        sys.exit(f"bundle_wine: {exc}")
