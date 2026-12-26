#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Developer cross-check for the Studio x64 graphics path, using pyelftools."""
import argparse
import json
from pathlib import Path
import re
import sys

from elftools.common.exceptions import ELFError
from elftools.elf.elffile import ELFFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bundle_wine as bundle
import graphics_check as graphics
from compat_ui import native


SHARE = "share/dawlab/"
PROVENANCE = SHARE + "notices/vkd3d-proton/LICENSES/provenance.json"
COMPONENTS = ("dxvk", "vkd3d-proton", "wine")
BACKENDS = graphics.BACKENDS


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def audit_sources(root, paths):
    def file(name):
        return graphics.regular(native.member(root, name), [root])

    manifest = file(SHARE + "runtime.json")
    expected = file(SHARE + "runtime.json.sha256").read_text().split()
    native.require(expected == [bundle.digest(manifest), "runtime.json"], "runtime.json checksum")
    runtime = read(manifest)
    hashes = {}

    def verified(name):
        path = file(name)
        hashes[name] = bundle.digest(path)
        native.require(hashes[name] == runtime["files"][name]["sha256"], "checksum: " + name)
        return path

    sources = read(verified(SHARE + "sources/SOURCES.json"))
    provenance = read(verified(PROVENANCE))
    components = {k: runtime["components"][k] for k in COMPONENTS}
    for key, info in components.items():
        native.require(all(sources[key][f] == info[f] for f in ("package", "version", "upstream")),
                       "source metadata: " + key)
        if sources[key]["archive"]:
            archive = sources[key]["archive"]
            native.require(archive.startswith(SHARE + "sources/"), "source path: " + key)
            verified(archive)
    vkd = components["vkd3d-proton"]
    native.require(provenance["release"]["tag_name"] == "v" + vkd["version"]
                   and provenance["asset"]["digest"] == "sha256:" + vkd["archive_sha256"]
                   and provenance["asset"]["name"] == vkd["archive"], "vkd3d release")
    source = sources["vkd3d-proton"]["archive"]
    native.require(source and provenance["source"][Path(source).name] == hashes[source], "vkd3d source")
    version = re.match(r"^(\d+)\.(\d+)(?:[.-]|$)", components["dxvk"]["version"])
    native.require(version and tuple(map(int, version.groups())) >= (2, 1), "vkd3d needs DXVK >= 2.1")
    for name in paths:
        path = verified(name)
        if name.endswith(".dll"):
            bundle.pe(path, 64, external=not name.startswith(graphics.WINE))
        if name.startswith("runtime/vkd3d-proton/"):
            native.require(provenance["x64"][path.name] == hashes[name], "vkd3d DLL: " + name)
    missing = [v for v in runtime["missing_materials"] if v.partition(":")[0] in COMPONENTS]
    return dict(components=components, sources={k: sources[k] for k in COMPONENTS},
                missing_materials=missing, runtime_complete=runtime["complete"], hashes=hashes)


def exported(path, names):
    with path.open("rb") as stream:
        symbols = ELFFile(stream).get_section_by_name(".dynsym")
        if not symbols:
            return []
        return sorted({s.name for s in symbols.iter_symbols()
                       if s.name in names and s["st_shndx"] != "SHN_UNDEF"
                       and s["st_info"]["bind"] in ("STB_GLOBAL", "STB_WEAK")
                       and s["st_info"]["type"] == "STT_FUNC"
                       and s["st_other"]["visibility"] in ("STV_DEFAULT", "STV_PROTECTED")})


def inspect_host(root, report, dirs=graphics.LIBS):
    resolver = native.Resolver(root, dirs)
    wine = root / graphics.UNIX
    results = {}
    for name in ("winevulkan.so", "win32u.so", *BACKENDS):
        path = native.member(wine, name)
        results[name] = resolver.walk([path], bundled=False, wine=wine)
    for name in ("win32u.so", "winex11.so"):
        data = (wine / name).read_bytes()
        results[name]["loader_literal"] = b"libvulkan.so.1\0" in data
    loader = Path(report["loader"])
    results["loader"] = resolver.walk([loader], bundled=False)
    required = {"vkEnumerateInstanceVersion", "vkGetInstanceProcAddr", "vkCreateInstance"}
    missing = required.difference(exported(loader, required))
    if missing:
        results["loader"]["issues"].append("missing exports: " + ", ".join(sorted(missing)))
    drivers = {}
    for row in report["drivers"]:
        if row["code"] != "candidate":
            continue
        path = Path(row["library"])
        try:
            info = resolver.walk([path], bundled=False)
            info["exports"] = exported(path, {"vk_icdGetInstanceProcAddr", "vkGetInstanceProcAddr"})
            if not info["exports"]:
                info["issues"].append("missing ICD entry point")
        except (OSError, RuntimeError, ValueError, ELFError) as exc:
            info = {"issues": [str(exc)]}
        drivers[str(path)] = info
    return dict(native=results, icds=drivers)


def audit(root):
    root = root.resolve(strict=True)
    check = graphics.check(root)
    result = dict(schema=1, check=check, ok=False)
    paths = check["files"] + [graphics.UNIX + n for n in BACKENDS]
    result.update(audit_sources(root, paths))
    if not check["ok"]:
        return result
    result.update(inspect_host(root, check))
    # A missing optional ICD must not veto an otherwise usable system.
    libs = result["native"]
    result["ok"] = (all(not libs[name]["issues"] for name in ("loader", "winevulkan.so", "win32u.so"))
                    and any(not libs[name]["issues"] for name in BACKENDS)
                    and any(not item["issues"] for item in result["icds"].values()))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path)
    try:
        result = audit(parser.parse_args().root)
    except (OSError, RuntimeError, TypeError, KeyError, ValueError, AttributeError, ELFError) as exc:
        result = dict(schema=1, ok=False, error=str(exc))
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
