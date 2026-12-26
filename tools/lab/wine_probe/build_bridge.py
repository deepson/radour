#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline x86-64 native yabridge VST2 pair. Compile only pinned sources, never load the resulting DSOs."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import re
import stat
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
SOURCES = {
    # local name: (owner/repo, tag, repository commit, tarball SHA-256)
    "yabridge-5.1.1": ("robbert-vdh/yabridge", "5.1.1", "d9286758c05ae4a1d1385c36b5d041dc84b21b76",
                       "a1b2de847117a41d7c2c9142846449737ddeb1e6a5d0c4c9f06b7c97604fc4a0"),
    "asio-1.38.2": ("chriskohlhoff/asio", "asio-1-38-2", "8806a6803cde7054c3049d3666d3ec36786568c5",
                    "9f2648fa483e58a6bf848d970ee0ea650ca19ed7769dfa520ed4f7b8d27af1db"),
    "bitsery-5.2.5": ("fraillt/bitsery", "v5.2.5", "9bebfd4911b8ef52c5a67754ccb87a8fd5223414",
                      "22a6d92ac030e999b53d57a0c9afe28723766595c6d00c91ab9c5637d4ed0eec"),
    "filesystem-1.5.16": ("gulrak/filesystem", "v1.5.16", "c306390e0d5670e3d832e7798d27e99e41668a9b",
                          "f4a098ed48e3b25b87b2be84cde58c884177af6b4ce27666ed2dbfe907b24418"),
    "tomlplusplus-3.4.0": ("marzer/tomlplusplus", "v3.4.0", "30172438cee64926dc41fdd9c11fb3ba5b2ba9de",
                           "8517f65938a4faae9ccf8ebb36631a38c1cadfb5efa85d9a72e15b9e97d25155"),
}
DSO = "libyabridge-vst2.so"
REF_SHA = "59bdb96357be29a6793e89216b7a7158ab7d8e93ffe102b7af5537c094a6300d"
PATCH_SHA = "4ea7fb25c0dbe73ee8768602faac8ba4a0502c7dbb37c1daeefe899be9b09dee"
TRACK_SHA = "c231ac092e168f5114f635f3331f5f031db2f63423468d4b5db9b712abb7b470"
HEADER = "src/common/communication/vst2.h"
CANDIDATE_SHA = "b5d10ceb485855938e8507acef0ba88d1cc749274fddce8ffb75fd3c1dd69aae"
EXPORTS = ["VSTPluginMain", "main", "yabridge_plugin_init", "yabridge_version"]
FLAGS = ["-std=c++20", "-pthread", "-O2", "-fPIC", "-fvisibility=hidden", "-fvisibility-inlines-hidden",
         "-fno-fast-math", "-fstack-protector-strong", "-D_FORTIFY_SOURCE=2", "-msse2", "-include", "cstdint",
         "-UNDEBUG", "-DWITH_CLAP", "-DWITH_VST3", "-DASIO_MUTABLE_BUFFER=mutable_buffer",
         "-I", "src/common/config", "-isystem", "src/include", "-I/usr/include/dbus-1.0",
         "-I/usr/lib/dbus-1.0/include"]
LINK = ["-shared", "-Wl,-soname," + DSO, "-Wl,--as-needed,--no-undefined,-z,relro,-z,now,-z,noexecstack",
        "-pthread"]
CONFIG = {"clap_plugin_name": "libyabridge-clap.so", "vst2_plugin_name": DSO,
          "vst3_plugin_name": "libyabridge-vst3.so", "host_binary_64bit": "yabridge-host.exe",
          "host_binary_32bit": "yabridge-host-32.exe", "VCS_VERSION": "5.1.1"}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    check(stat.S_ISREG(path.lstat().st_mode), "unexpected input type")
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def unpack(archives, root):
    flags = list(FLAGS)
    for name, (_, _, commit, digest) in SOURCES.items():
        path = archives / (name + ".tar.gz")
        check(stat.S_ISREG(path.lstat().st_mode) and path.stat().st_size <= 16*1024**2, "invalid source archive")
        with path.open("rb") as f:
            check(hashlib.file_digest(f, "sha256").hexdigest() == digest, f"unknown {name} archive")
            f.seek(0)
            with tarfile.open(fileobj=f, mode="r:gz") as archive:
                check(archive.pax_headers.get("comment") == commit, f"unexpected {name} revision")
                plugin = name == "yabridge-5.1.1"
                prefix = "src" if plugin else "include"
                for member in archive:
                    p = Path(member.name)
                    check(not p.is_absolute() and ".." not in p.parts, "unexpected source path")
                    if not member.isfile() or len(p.parts) < 3 or p.parts[1] != prefix:
                        continue
                    if plugin and p.parts[2] not in ("plugin", "common", "include"):
                        continue
                    if p.suffix.lower() not in (".h", ".hpp", ".inc", ".ipp", ".cpp", ".in", ".tpp", ".inl",
                                                 ".hh") and p.name != "meson.build":
                        continue
                    dest = root.joinpath(*p.parts[1:]) if plugin else (root / name).joinpath(*p.parts[1:])
                    dest.parent.mkdir(exist_ok=True, parents=True)
                    with dest.open("xb") as target:
                        target.write(archive.extractfile(member).read())
                if not plugin:
                    flags += ["-isystem", name + "/include"]
    for filename in ("config.h", "version.h"):
        path = root / "src/common/config" / filename
        source = path.with_suffix(".h.in").read_text()
        path.write_text(re.sub(r"@([A-Za-z0-9_]+)@", lambda m: CONFIG[m[1]], source))
    text = (root / "src/plugin/meson.build").read_text().split("vst2_plugin_sources = files(", 1)[1].split(")", 1)[0]
    units = [str((root / "src/plugin" / x).resolve().relative_to(root)) for x in re.findall(r"'([^']+\.cpp)'", text)]
    check(len(set(units)) == len(units) == 17, "unexpected VST2 source list")
    return flags, units


def abi(path, cmd):
    info = cmd(["/usr/bin/readelf", "-W", "-h", "-l", "-d", "--dyn-syms", str(path)])
    symbols = [s.split() for s in info.splitlines() if re.match(r"\s*\d+:\s+[a-f0-9]+\s+", s)]
    check("__assert_fail@GLIBC" in info, "asserts removed in a build requiring side effects")
    public = sorted(x[7] for x in symbols if len(x) >= 8 and x[4:6] == ["GLOBAL", "DEFAULT"]
                    and x[6] != "UND")
    check(public == EXPORTS and all(x[3] == "FUNC" for x in symbols if len(x) >= 8 and x[7] in public),
          "unexpected ELF exports")
    check("ELF64" in info and "X86-64" in info and "DYN (Shared object file)" in info, "wrong target")
    check(re.findall(r"\(SONAME\).*?\[(.*?)\]", info) == [DSO], "unexpected SONAME")
    check(not re.search(r"\((?:RPATH|RUNPATH|TEXTREL)\)", info), "unsafe dynamic path or relocation")
    check("GNU_RELRO" in info and re.search(r"GNU_STACK[^\n]* RW ", info), "unexpected stack or RELRO")
    return {"exports": public, "needed": sorted(re.findall(r"\(NEEDED\).*?\[(.*?)\]", info)),
            "versions": sorted(set(re.findall(r"@(GLIBC[_A-Z]*[.\d]+|CXXABI_[.\d]+|GCC_[.\d]+)", info))),
            "sha256": sha(path)}


def insert(path, original, replacement):
    source = path.read_text()
    check(source.count(original) == 1, "unexpected tracking target")
    path.write_text(source.replace(original, replacement))


def track_accept(root):
    insert(root / HEADER, "        host_plugin_process_replacing_.connect();", """
        {
            lab_ack::bind_scope capture(lab_counter_);
            host_plugin_process_replacing_.connect();
        }""")
    insert(root / HEADER, "    SocketHandler host_plugin_control_;",
           "    SocketHandler host_plugin_control_;\n    lab_ack::state lab_counter_;")


def build(archives, reference, out, jobs, track=False):
    check(sha(reference) == REF_SHA, "unknown reference library")
    reference = reference.resolve(strict=True)
    if reference.parts[-3:-1] == ("runtime", "yabridge"):
        check(not out.resolve().is_relative_to(reference.parents[2]), "build outside the Studio tree")
    delta = (HERE / "isolated-ack.patch").read_bytes()
    check(hashlib.sha256(delta).hexdigest() == PATCH_SHA, "review patch")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="src-") as name:
        root = Path(name)
        env = {"HOME": name, "TMPDIR": name, "PATH": "/usr/bin:/bin", "LC_ALL": "C", "SOURCE_DATE_EPOCH": "1"}
        flags, units = unpack(archives, root)
        original = (root / HEADER).read_bytes()
        if track:
            tracking = root / "src/common/config/ack_tracking.h"
            tracking.write_bytes((HERE / "ack_tracking.h").read_bytes())
            check(sha(tracking) == TRACK_SHA, "unknown tracking hooks")
            flags.append('-DASIO_CUSTOM_HANDLER_TRACKING="ack_tracking.h"')
            insert(root / "src/plugin/bridges/common.h", "              io_context_.run();",
                   "              lab_ack::listener observe(sockets_.lab_counter_);\n              io_context_.run();")
            track_accept(root)
        def cmd(argv, data=None):
            return subprocess.check_output(argv, input=data or b"", timeout=180, env=env, cwd=root).decode()
        report = {"schema": "lab-bridge-v1", "archives": SOURCES, "patch": PATCH_SHA,
                  "tracking": TRACK_SHA if track else None,
                  "compiler": cmd(["/usr/bin/g++", "-dumpfullversion"]).strip(), "flags": flags, "link": LINK,
                  "reference": abi(reference, cmd)}
        objects = [f"unit-{i:02d}.o" for i in range(len(units))]
        def compile_one(i):
            print(units[i], flush=True)
            cmd(["/usr/bin/g++", *flags, "-MMD", "-c", units[i], "-o", objects[i]])
        def compile_set(ids):
            with ThreadPoolExecutor(max_workers=jobs) as pool:
                list(pool.map(compile_one, ids))
        def link(label):
            (out / label).mkdir()
            path = out / label / DSO
            cmd(["/usr/bin/g++", *LINK, *objects, "-ldl", "-lrt", "-o", str(path)])
            report[label] = abi(path, cmd)
            check(report[label]["needed"] == report["reference"]["needed"], "changed dependencies")
            check((b"LAB_VST2_ACK" in path.read_bytes()) == track, "unexpected tracking state")
        compile_set(range(len(units)))
        # Upstream 5.1.1 uses assert(pipe(...)) and assert(waitpid(...)).
        # Look at process.o itself, as Asio can independently import pipe().
        process = objects[units.index("src/common/process.cpp")]
        imports = {s.split()[-1] for s in cmd(["/usr/bin/nm", "-u", process]).splitlines() if s.split()}
        check({"pipe", "waitpid", "__assert_fail"} <= imports, "missing process initialization calls")
        link("baseline")
        affected = [i for i, obj in enumerate(objects)
                    if any((root / p).resolve() == root / HEADER
                           for p in (root / obj).with_suffix(".d").read_text().split() if p.endswith("vst2.h"))]
        check(affected and "src/plugin/bridges/vst2.cpp" in [units[i] for i in affected], "incomplete dependencies")
        report["rebuilt"] = [units[i] for i in affected]
        if track:
            (root / HEADER).write_bytes(original)
        cmd(["/usr/bin/patch", "-p1", "--batch", "--fuzz=0"], delta)
        check(sha(root / HEADER) == CANDIDATE_SHA, "candidate differs")
        if track:
            track_accept(root)
        compile_set(affected)
        link("split")
        check(report["baseline"]["sha256"] != report["split"]["sha256"], "identical outputs")
        check(report["baseline"]["versions"] == report["split"]["versions"], "changed symbol versions")
        (out / "build.json").write_text(json.dumps(report, indent=2)+"\n")
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for key in ("archives", "reference", "out"):
        parser.add_argument("--"+key, type=Path, required=True)
    parser.add_argument("--jobs", type=int, choices=(1, 2, 3), default=2)
    parser.add_argument("--track", action="store_true", help="count process socket readiness on wine-stdio")
    result = build(**vars(parser.parse_args()))
    for label in ("baseline", "split"):
        print(label, result[label]["sha256"])
