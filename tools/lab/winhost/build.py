#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the DAW Lab VST2/VST3 host and clients, no network or installed bridge."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import subprocess as sp
import tarfile

import sources as targets

HERE = Path(__file__).resolve().parent
RELEASE = "dawlab-1+7529c2d6"
DEST = {"vst3sdk": "sdk", "vst3_base": "sdk/base",
        "vst3_pluginterfaces": "sdk/pluginterfaces", "vst3_public_sdk": "sdk/public.sdk"}


def prepare(archives, root):
    files = []
    for line in (HERE/"SHA256SUMS").read_text().splitlines():
        digest, name = line.split()
        archive = archives/name
        if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
            raise ValueError(f"source hash mismatch: {name}")
        files.append((archive, name.partition("-")[0]))
    root.mkdir(parents=True, exist_ok=False)
    for archive, key in files:
        dest = root/DEST.get(key, "headers/"+key)
        with tarfile.open(archive, "r:gz") as src:
            for m in src:
                if not m.isfile():
                    continue
                m.name = m.name.partition("/")[2]
                src.extract(m, dest, filter="data")
    with (HERE/"sdk-3.7.7.diff").open() as patch:
        sp.run(["patch","-p1","-f"], cwd=root/"sdk", stdin=patch, check=True)


def sync_sources(root):
    # The VST sources in Git are authoritative, also for incremental builds.
    # No external bridge archive, auto-discovery or network access.
    for src in (HERE/"src").rglob("*"):
        if src.is_file():
            dst = root/src.relative_to(HERE)
            if not dst.exists() or src.read_bytes() != dst.read_bytes():
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
    values = dict(clap_plugin_name="", vst2_plugin_name="dawlab-vst2.so",
                  vst3_plugin_name="dawlab-vst3.so", host_binary_64bit="dawlab-wine.exe",
                  host_binary_32bit="", VCS_VERSION=RELEASE)
    for name in ("config.h", "version.h"):
        path = root/"src/common/config"/name
        content = re.sub(r"@(\w+)@", lambda m: values[m[1]], Path(str(path)+".in").read_text())
        if not path.exists() or path.read_text() != content:
            path.write_text(content)


def sdk_units(root, name):
    parent = "sdk"
    text = (root/parent/"meson.build").read_text()
    groups = re.findall(r"^\s*"+name+r"\s*\+?= files\((.*?)\)", text, re.S|re.M)
    blocks = [groups[0]]
    return [str((root/parent/f).resolve(strict=True).relative_to(root)) for block in blocks
            for f in re.findall(r"'([^']+\.cpp)'", block)]


def plan(root):
    flags = ("-m64 -std=c++20 -O2 -fPIC -fvisibility=hidden -fvisibility-inlines-hidden "
             "-fstack-protector-strong -D_FORTIFY_SOURCE=2 -msse2 -include cstdint -UNDEBUG "
             "-DRELEASE=1 -DWITH_VST3 -Wno-multichar -Wno-cpp -Isrc/common/config -Isrc/include "
             "-isystem sdk -isystem headers/asio/asio/include -isystem headers/bitsery/include "
             "-isystem headers/function2/include -isystem headers/ghc_filesystem/include "
             "-isystem headers/tomlplusplus/include")
    native = "-pthread "+sp.check_output(["pkg-config","--cflags","dbus-1"],text=True).strip()
    wine = ("-DNOMINMAX -Wno-attributes -Wno-ignored-attributes -D__WINE_WINSOCKAPI_STDLIB_H "
            "-D_WINSOCKAPI_ -D__IFileOperation_INTERFACE_DEFINED__ -D__WINE_SAL_H__")
    harden = "-Wl,-z,relro,-z,now,-z,noexecstack,--build-id=sha1"
    lines = ["rule link", "  command = g++ -s -shared -pthread -Wl,--no-undefined "+harden+" -o $out $in -ldbus-1 -ldl -lrt",
             "rule linkwine", "  command = wineg++ -m64 -s -mwindows "+harden+" -o bin/dawlab-wine.exe $in -lrt -lole32 -lshell32 -luuid -lpthread -lxcb -lsystemd"]
    for key, compiler, extra in (("native","g++",native),("wine","wineg++",wine)):
        lines += ["rule "+key, f"  command = {compiler} {flags} {extra} -MD -MF $out.d -c $in -o $out",
                  "  depfile = $out.d", "  deps = gcc"]
    lines.append("build obj/dawlab-rt.o: native src/wine-host/audio_thread.cc")
    objects = set()
    for key, target, name, sdk in (
            ("native","bin/dawlab-vst2.so","vst2_plugin_sources",None),
            ("native","bin/dawlab-vst3.so","vst3_plugin_sources","sdk_sources"),
            ("wine","bin/dawlab-wine.exe bin/dawlab-wine.exe.so","host_sources","sdk_hosting_sources")):
        host = key == "wine"
        sources = list(getattr(targets, name))
        if sdk:
            for group in ("base_sources","pluginterfaces_sources","sdk_common_sources",sdk):
                sources += sdk_units(root,group)
        files = ["obj/dawlab-rt.o"] if host else []
        for source in sources:
            obj = f"obj/{key}/{source}.o"
            if obj not in objects:
                lines.append(f"build {obj}: {key} {source}")
                objects.add(obj)
            files.append(obj)
        lines.append("build "+target+": "+("linkwine" if host else "link")+" "+" ".join(files))
    (root/"bin").mkdir(exist_ok=True)
    (root/"build.ninja").write_text("\n".join(lines)+"\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sources", type=Path)
    parser.add_argument("work", type=Path)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--install", type=Path)
    args = parser.parse_args()
    root = args.work.resolve()
    # Do not silently use sources from another revision in an incremental build.
    signed_inputs = [HERE/"SHA256SUMS", HERE/"sdk-3.7.7.diff"]
    stamp = hashlib.sha256(RELEASE.encode()+b"".join(p.read_bytes() for p in signed_inputs)).hexdigest()
    if not root.exists():
        prepare(args.sources,root)
        (root/".dawlab-inputs").write_text(stamp)
    elif not (root/".dawlab-inputs").is_file() or (root/".dawlab-inputs").read_text()!=stamp:
        parser.error("Use a new private build directory for changed sources")
    sync_sources(root)
    plan(root)
    sp.run(["g++", "-std=c++20", "-pthread", "-O2", "-Iheaders/asio/asio/include",
            HERE/"test_frame.cc", "-o","test-frame"],cwd=root,check=True)
    sp.run([root/"test-frame"],cwd=root,check=True,timeout=20)
    sp.run(["ninja","-j",str(args.jobs)], cwd=root,check=True)
    if args.install:
        dest = args.install
        (dest/"windows").mkdir(exist_ok=True,parents=True)
        for name in ("dawlab-vst2.so","dawlab-vst3.so","dawlab-wine.exe","dawlab-wine.exe.so"):
            shutil.copy2(root/"bin"/name,dest/name)
        shutil.copy2(HERE/"COPYING",dest/"windows/COPYING")
        shutil.copy2(HERE/"ORIGIN",dest/"windows/ORIGIN")
        shutil.copy2(HERE/"catalog.py",dest/"dawlab-windows")
        (dest/"dawlab-windows").chmod(0o755)
        for name in ("compat_check", "installer", "scan_windows", "windows_vst"):
            shutil.copy2(HERE.parent/"distribution"/(name+".py"),dest/"windows")
        shutil.copy2(HERE.parent/"engine/windows_index.py",dest/"windows")


if __name__ == "__main__":
    main()
