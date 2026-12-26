#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read only explicitly named Proton distributions. Never invoke Steam, Proton, Wine or a plugin."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import sys
import tempfile
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import compat_check as compat
import windows_vst as vst

PROFILES = "75c999eba9b4d74f19819ec41103ec32c75442eb0a6432381bb014a006dc4409"
RUNTIME = "9bf4244c3984621a8a4f5c7221b40be13808ee2c63f2542e0f3c18826427cec8"
LIB = "files/lib/wine/x86_64-unix/"
NTDLL = LIB + "ntdll.so"
DLL = "files/lib/wine/x86_64-windows/ntdll.dll"
SYMBOLS = {"__wine_main", "__wine_spec_nt_header", "setpriority", "sched_setscheduler",
           "pthread_setschedparam", "sched_getparam", "sched_getscheduler", "dlopen"}
MARKERS = ("WINEFSYNC", "WINEESYNC", "/dev/ntsync", "PROTON_NO_NTSYNC", "PROTON_NO_ESYNC",
           "PROTON_NO_FSYNC", "RLIMIT_NICE", "futex_waitv", "__wine_spec_nt_header", "dlopen_dll")
FORBIDDEN = {"compatdata", "userdata", "pfx", "dosdevices", "drive_c", "shadercache"}
HOST_DIRS = tuple(map(Path, ("/usr/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu")))


class Issue(ValueError):
    """Fixed diagnostic codes only, without paths or launcher output."""


def need(ok, code):
    if not ok:
        raise Issue(code)


def physical(path, *, work=False):
    path = Path(path)
    forbidden = FORBIDDEN | ({"steam", ".steam", "steamapps", "compatibilitytools.d"} if work else set())
    need(path.is_absolute() and ".." not in path.parts and not str(path).startswith("//") and
         str(path).isprintable() and not set(":;").intersection(str(path)) and
         not forbidden.intersection(p.casefold() for p in path.parts), "invalid_path")
    # Reject links before inspecting any descendants. No search of the containing library.
    parent = Path("/")
    for part in path.parts[1:]:
        parent /= part
        need(not stat.S_ISLNK(parent.lstat().st_mode), "symlink")
    return path


def read(path, digest=None, *, executable=False, limit=16 * 1024**2):
    item = physical(path).lstat()
    need(stat.S_ISREG(item.st_mode) and 0 < item.st_size <= limit, "file_type_or_size")
    if executable:
        need(os.access(path, os.X_OK) and not item.st_mode & (stat.S_ISUID | stat.S_ISGID), "unsafe_mode")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        opened = os.fstat(stream.fileno())
        need(os.path.samestat(item, opened), "changed_input")
        raw = stream.read(item.st_size + 1)
    need(len(raw) == item.st_size, "changed_input")
    if digest is not None:
        need(hashlib.sha256(raw).hexdigest() == digest, "changed_hash")
    return raw


def profiles():
    return json.loads(read(HERE / "profiles.json", PROFILES))


def read_distribution(script):
    need(script.name == "proton", "expected_proton_script")
    root = script.parent
    script_data = read(script, executable=True, limit=1024**2)
    need(script_data.startswith(b"#!") and b"STEAM_COMPAT_DATA_PATH" in script_data, "launcher_header")
    known = profiles()
    script_digest = hashlib.sha256(script_data).hexdigest()
    need(any(script_digest == row["files"]["proton"] for row in known.values()), "unreviewed_launcher")
    version = read(root / "version", limit=4096).decode("ascii").strip()
    need(version in known, "unreviewed_distribution")
    record = known[version]
    target = re.findall(rb'^CURRENT_PREFIX_VERSION="([^"]+)"$', script_data, re.M)
    need(target == [record["prefix_version"].encode()], "prefix_revision")
    images = {}
    for rel, digest in record["files"].items():
        images[rel] = read(root / rel, digest, executable=(rel == "proton" or rel.startswith("files/bin/")))
    need(images["proton"] == script_data, "changed_input")
    # Both DAW helpers prefer wine64 and lib64/wine if present. Never let a
    # newly added file silently take precedence over a reviewed file.
    need(os.path.lexists(root / "files/bin/wine64") == ("files/bin/wine64" in images)
         and not os.path.lexists(root / "files/lib64"), "shadow_loader_or_library")
    return version, record, images


def bits(raw):
    need(len(raw) >= 64 and raw[:4] == b"\x7fELF" and raw[5:7] == b"\x01\x01", "elf_header")
    machine = struct.unpack_from("<H", raw, 18)[0]
    need((raw[4], machine) in ((1, 3), (2, 62)), "elf_architecture")
    return raw[4] * 32


def elf64(raw):
    """Parse only the pinned little-endian ELF64 images, with no ldd, dlopen or subprocess."""
    need(bits(raw) == 64, "need_elf64")
    header = struct.unpack_from("<16sHHIQQQIHHHHHH", raw)
    ph, sh = header[5:7]
    hsize, psize, pn, ssize, sn = header[8:13]
    need(header[1] in (2, 3) and hsize == 64 and psize == 56 and 0 < pn <= 256
         and ssize == 64 and 0 < sn <= 1024 and 64 <= ph <= len(raw) - pn * psize
         and 64 <= sh <= len(raw) - sn * ssize, "elf_tables")

    def part(offset, length):
        need(0 <= offset <= len(raw) - length, "elf_bounds")
        return raw[offset:offset + length]

    def cstring(table, start):
        end = table.find(b"\0", start)
        need(start < len(table) and end >= start, "elf_string")
        return table[start:end].decode("ascii")

    sections = [struct.unpack_from("<IIQQQQIIQQ", raw, sh + i * ssize) for i in range(sn)]
    needed, imports, exports = set(), set(), set()
    interpreter = None
    for i in range(pn):
        entry = struct.unpack_from("<IIQQQQQQ", raw, ph + i * psize)
        if entry[0] == 3:
            interpreter = cstring(part(entry[2], entry[5]), 0)
            need(interpreter == "/lib64/ld-linux-x86-64.so.2", "unexpected_interpreter")
    for section in sections:
        kind, link = section[1], section[6]
        if kind not in (6, 11):
            continue
        need(link < len(sections) and sections[link][1] == 3, "elf_string_table")
        names = part(*sections[link][4:6])
        data = part(*section[4:6])
        step = 16 if kind == 6 else 24
        need(section[9] == step and len(data) % step == 0, "elf_stride")
        if kind == 6:
            for tag, idx in struct.iter_unpack("<qQ", data):
                if tag == 0:
                    break
                need(tag not in (15, 29), "unexpected_rpath")
                if tag == 1:
                    name = cstring(names, idx)
                    need(re.fullmatch(r"[a-zA-Z0-9._+-]+", name), "unsafe_soname")
                    needed.add(name)
        else:
            for idx, info, visibility, definition, _, _ in struct.iter_unpack("<IBBHQQ", data):
                name = cstring(names, idx)
                if name in SYMBOLS and info >> 4 in (1, 2) and visibility & 3 == 0:
                    (exports if definition else imports).add(name)
    return dict(architecture="ELF64/x86_64", interpreter=interpreter, needed=sorted(needed),
                imports=sorted(imports), exports=sorted(exports))


def winelib(studio):
    inventory = json.loads(read(studio / "share/dawlab/runtime.json", RUNTIME))
    selected = {k: v for k, v in inventory["files"].items() if k.startswith("runtime/yabridge/")}
    need(len(selected) == 9, "bridge_inventory")
    files = {Path(key).name: read(studio / key, meta["sha256"], executable=True)
             for key, meta in selected.items()}
    for part in ("bin", "lib"):
        need(not os.path.lexists(studio / "runtime/yabridge" / part), "split_bridge")
    need(files["yabridge-host.exe"].startswith(b"#!") and b"WINELOADER" in files["yabridge-host.exe"],
         "winelib_launcher")
    host = elf64(files["yabridge-host.exe.so"])
    need("__wine_spec_nt_header" in host["exports"], "winelib_export")
    return host


def synthetic(base, version=None, arch="win64"):
    home = base / "home"
    home.mkdir(mode=0o700, exist_ok=True)
    prefix = base / ("proton-fixture/pfx" if version else "wine-fixture")
    (prefix / "drive_c/windows/system32").mkdir(parents=True)
    (prefix / "dosdevices").mkdir()
    (prefix / "dosdevices/c:").symlink_to("../drive_c")
    (prefix / "system.reg").write_text(f"WINE REGISTRY Version 2\n#arch={arch}\n")
    if version:
        (prefix.parent / "version").write_text(version + "\n")
    return prefix


def selection(studio, chosen, prefix, home):
    proton = chosen.name == "proton"
    env = {"HOME": str(home), "XDG_DATA_HOME": str(home / "data")}
    result = compat.check(studio, chosen, prefix, env)
    args = SimpleNamespace(command="status", root=studio, prefix=prefix, loader=None,
                           proton=chosen if proton else None, wine=None if proton else chosen,
                           profile=None, dxvk=False, vkd3d=False)
    status = vst.status(args)
    return result, status, args


def contracts(studio, script, loader, version, base):
    fake = synthetic(base, version)
    flat = synthetic(base)
    home = base / "home"
    result = {}
    for mode, chosen, prefix in (("proton", script, fake), ("flat_wine", loader, flat)):
        diag, status, args = selection(studio, chosen, prefix, home)
        need(diag["ok"] and diag["ready"] and diag["vst"]["ok"] and status["static_ok"], "helper_rejected")
        distribution = vst.runtime(args)
        expected = distribution.environment(prefix, {})
        host = diag["vst"]["environment"]
        need(distribution.loader == loader and distribution.server == loader.parent / "wineserver"
             and all(host.get(k) == v for k, v in expected.items()), "loader_or_host_disagreement")
        is_proton = mode == "proton"
        installer = diag["installer"]
        need(installer["program"] == str(chosen) and installer["verb"] == ("run" if is_proton else None),
             "installer_disagreement")
        if is_proton:
            need(distribution.proton["mode"] == "direct-wine" and diag["prefix_version"] == version
                 and host["WINEDLLPATH"] == str(script.parent / "files/lib/wine")
                 and installer["environment"]["STEAM_COMPAT_DATA_PATH"] == str(fake.parent), "proton_contract")
        else:
            need(distribution.proton is None and "WINEDLLPATH" not in host, "unexpected_flat_wine_override")
        result[mode] = {"compat_check": True, "windows_vst": True, "wine_loader": loader.name,
                        "installer": "proton run" if is_proton else loader.name, "vst": "direct-wine",
                        "host_environment_keys": sorted(host)}
    diag, status, _ = selection(studio, loader, fake, home)
    need(not diag["ok"] and diag["code"] == "proton_prefix" and not status["static_ok"], "prefix_guard_failed")
    result["flat_loader_rejects_proton_pfx"] = True
    if loader.name == "wine64":
        diag, status, _ = selection(studio, loader.with_name("wine"), flat, home)
        need(not diag["ok"] and not status["static_ok"], "accepted_32bit_loader")
        result["flat_loader_rejects_32bit"] = True
    return result


def inspect(studio, script, work):
    version, record, images = read_distribution(script)
    root = script.parent
    selected = "files/bin/wine64" if "files/bin/wine64" in images else "files/bin/wine"
    loader = root / selected
    binaries = {name: elf64(raw) for name, raw in images.items()
                if name in (selected, "files/bin/wineserver", "files/bin/wine64-preloader") or name.startswith(LIB)}
    need("__wine_main" in binaries[NTDLL]["exports"] and
         all(name.encode() in images[NTDLL] for name in ("__wine_spec_nt_header", "dlopen_dll")),
         "unix_ntdll")
    vst.pe64(root / DLL)
    binaries["studio/yabridge-host.exe.so"] = winelib(studio)
    required = {lib for obj in binaries.values() for lib in obj["needed"]}
    internal = {Path(name).name for name in binaries if name.startswith(LIB)}
    host = sorted(required - internal)
    missing = [lib for lib in host if not any((d / lib).is_file() for d in HOST_DIRS)]
    evidence = {k: [name for name in MARKERS if name.encode() in images[k]]
                for k in ("proton", "files/bin/wineserver", NTDLL)}
    wine = re.findall(rb"(?<![ -~])wine-(\d+\.\d+(?:\.\d+)?(?: \(Staging\))?)\x00", images[NTDLL])
    need(len(wine) == 1, "wine_version")
    with tempfile.TemporaryDirectory(prefix="lab-proton-", dir=work) as temporary:
        checks = contracts(studio, script, loader, record["prefix_version"], Path(temporary))
    return dict(version=version, prefix_revision=record["prefix_version"], wine=wine[0].decode(),
                selected_loader=selected, wine_bits=bits(images["files/bin/wine"]), pe_ntdll="PE32+/x86_64",
                sha256=record["files"], marker_strings=evidence, elf=binaries, checks=checks,
                direct_host_sonames=host, missing_host_filenames=missing, static_ok=not missing)


def probe(studio, scripts, work):
    need(1 <= len(scripts) <= 2 and len(set(scripts)) == len(scripts), "one_or_two_distinct_launchers")
    physical(studio, work=True)
    physical(work, work=True)
    roots = [script.parent for script in scripts] + [studio]
    need(work.is_dir() and not any(work.is_relative_to(path) for path in roots), "scratch_inside_input")
    # Import only the source-tree modules. A package path must never be able to
    # supply Python code. Require matching installed scripts for a passing result.
    helpers = {}
    for name in ("compat_check.py", "windows_vst.py"):
        installed = "dawlab-" + name.removesuffix(".py").replace("_", "-")
        src = read(HERE.parent / name)
        packaged = read(studio / "lib/ardour9" / installed, executable=True)
        helpers[name] = {"sha256": hashlib.sha256(src).hexdigest(), "installed_matches": src == packaged}
    rows = []
    for script in scripts:
        try:
            rows.append(inspect(studio, script, work))
        except Issue as e:
            rows.append({"static_ok": False, "error": str(e)})
        except (OSError, ValueError, struct.error, vst.Problem):
            rows.append({"static_ok": False, "error": "invalid_or_missing_input"})
    return {"schema": 1, "read_only_inputs": True, "executed": False, "synthetic_prefixes": True,
            "helpers": helpers,
            "runtime_sha256": RUNTIME, "profiles_sha256": PROFILES, "distributions": rows,
            "static_ok": all(row["static_ok"] for row in rows)
                         and all(row["installed_matches"] for row in helpers.values()),
            "limits": ["no_steam_runtime", "no_real_prefix", "no_dynamic_linking_or_plugin_loading",
                       "no_device_or_scheduler_measurement", "markers_do_not_establish_active_sync"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--studio", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True, help="existing scratch directory outside Steam")
    parser.add_argument("--proton", type=Path, action="append", required=True, help="absolute script path, once or twice")
    args = parser.parse_args()
    try:
        result = probe(args.studio, args.proton, args.work)
    except (Issue, OSError) as exc:
        result = {"static_ok": False, "executed": False, "error": str(exc) if isinstance(exc, Issue) else "path"}
    print(json.dumps(result, sort_keys=True, indent=2))
    return 0 if result["static_ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
