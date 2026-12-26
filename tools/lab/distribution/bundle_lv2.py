#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage installed Linux LV2 bundles without installing or downloading anything."""
import argparse
import ctypes as C
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from urllib.parse import unquote, urlsplit
import xml.etree.ElementTree as ET

LV2 = Path("/usr/lib/lv2")
CALF_DATA = Path("/usr/share/calf")
SPDX = Path("/usr/share/licenses/spdx")
PACKAGES = {
    "lsp-plugins.lv2": ("lsp-plugins-lv2", "lsp-plugins", ["LGPL-3.0-or-later"],
                        ["lsp-plugins/html/licensing.html"]),
    "calf.lv2": ("calf", "calf", ["GPL-2.0-or-later", "LGPL-2.0-or-later"],
                 ["calf/AUTHORS", "calf/README.md", "calf/About.html"]),
    "sapistaEQv2.lv2": ("eq10q", "eq10q", ["GPL-3.0-or-later"], ["eq10q/README"]),
}
# Offline pointers from the installed project documentation. Neither
# these nor the recipe URLs prove availability of corresponding source.
SOURCE_LOCATORS = {
    "lsp-plugins.lv2": "https://github.com/sadko4u/lsp-plugins.git",
    "calf.lv2": "https://github.com/calf-studio-gear/calf",
    "sapistaEQv2.lv2": "https://sourceforge.net/projects/eq10q/",
}
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": "/nonexistent"}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def command(*args):
    return subprocess.check_output(args, env=ENV, text=True, encoding="utf-8", timeout=30)


def package_info(name):
    """Use the local package database only. Verify against original mtree hashes."""
    package, base, licenses, _ = PACKAGES[name]
    result = {"package": package, "version": None, "licenses": licenses,
              "recipe": f"https://gitlab.archlinux.org/archlinux/packaging/packages/{base}",
              "source_locator_unverified": SOURCE_LOCATORS[name],
              "source_included": False, "mtree_verified": False}
    installed = list(Path("/var/lib/pacman/local").glob(package + "-[0-9]*/desc"))
    hashes = {}
    if installed:
        require(len(installed) == 1, f"Ambiguous package records: {package}")
        desc = installed[0]
        record = {}
        for part in desc.read_text(encoding="utf-8").strip().split("\n\n"):
            key, *values = part.splitlines()
            record[key.strip("%")] = values
        require(record["NAME"] == [package], f"Wrong package: {desc}")
        result.update(version=record["VERSION"][0], licenses=record["LICENSE"],
                      architecture=record["ARCH"][0], upstream=record["URL"][0])
        with gzip.open(desc.with_name("mtree"), "rt", encoding="utf-8") as db:
            for line in db:
                entry = re.match(r"^\.(\/\S+) .*sha256digest=([0-9a-f]{64})", line)
                if entry:
                    path = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), entry[1])
                    hashes[Path(path)] = entry[2]
        require(hashes, f"No SHA-256 records for {package}")
        for line in desc.with_name("files").read_text(encoding="utf-8").splitlines():
            path = Path("/") / line
            asset = path.is_relative_to(LV2 / name) or (package == "calf" and path.is_relative_to(CALF_DATA))
            if asset and not line.endswith("/"):
                require(path.is_file(), f"Missing installed asset: {path}")
    return result, hashes


def copy_files(source, dest, hashes, extra=()):
    """Materialise links. Do not follow links to arbitrary host files or devices."""
    roots = (source, *extra)
    links = {}
    require(source.is_dir() and not source.is_symlink(), f"Invalid bundle: {source}")
    for path in sorted(source.rglob("*")):
        actual = path.resolve(strict=True)
        require(any(actual.is_relative_to(root) for root in roots), f"Unexpected link: {path}")
        if path.is_dir() and not path.is_symlink():
            continue
        require(actual.is_file(), f"Unsupported file: {path}")
        data = actual.read_bytes()
        if hashes:
            require(hashes.get(actual) == sha(data), f"Package hash mismatch: {path}")
        relative = path.relative_to(source)
        if path.is_symlink():
            links[str(relative)] = str(actual)
        output = dest / relative
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(data)
        output.chmod(0o755 if data.startswith(b"\x7fELF") else 0o644)
    return links


def fix_eq_ui(bundle):
    """Remove only unavailable optional GtkUI declarations, never DSP metadata."""
    edits = {}
    for ttl in sorted(bundle.glob("*.ttl")):
        text = ttl.read_text(encoding="utf-8")
        match = re.search(r"guiext:binary\s+<([^>]+)>", text)
        if not match or (bundle / match[1]).is_file():
            continue
        require(re.fullmatch(r"gui/[\w-]+\.so", match[1]), f"Unexpected EQ UI: {ttl}")
        start = text.index("##LV2 GUI extension")
        end = text.index("##LV2 plugin binary", start)
        gui = text[start:end]
        require("guiext:GtkUI" in gui and "lv2:binary" not in gui, f"Unexpected UI block: {ttl}")
        uri = re.search(r"^<([^>]+)>", gui, re.M)[1]
        updated, count = re.subn(r"(?m)^[ \t]*guiext:ui\s+<" + re.escape(uri) + r">;[ \t]*\n",
                                 "", text[:start] + text[end:])
        require(count == 1 and "lv2:binary" in updated, f"Cannot remove missing UI: {ttl}")
        edits[ttl.name] = {"missing_ui": match[1], "original_sha256": sha(ttl.read_bytes())}
        ttl.write_text(updated, encoding="utf-8")
    return edits


def calf_assets(bundle, hashes):
    data = bundle / "resources"
    copy_files(CALF_DATA, data, hashes)
    for xml in data.rglob("*.xml"):
        ET.parse(xml)
    require((data / "presets.xml").is_file() and (data / "gui").is_dir(), "Missing Calf presets or layouts")
    edits = {}
    for rc in sorted(data.rglob("gtk.rc")):
        text = rc.read_text(encoding="utf-8")
        for image in re.findall(r'bg_pixmap\[\w+\]\s*=\s*"([^"]+\.png)"', text):
            require((rc.parent / image).is_file(), f"Missing theme image: {image}")
        # GtkRC can resolve images relative to the RC file itself.
        updated = re.sub(r'(?m)^pixmap_path "/usr/(?:share/)?calf/styles/[^"]+"\s*$', "", text)
        if updated != text:
            edits[str(rc.relative_to(bundle))] = sha(rc.read_bytes())
            rc.write_text(updated, encoding="utf-8")
    paths = sorted(set(re.findall(rb"/usr/share/calf/sf2/[\w.-]+\.sf2", (bundle / "calf.so").read_bytes())))
    for path in paths:
        bank = data / "sf2" / Path(os.fsdecode(path)).name
        header = bank.read_bytes()[:12]
        require(header[:4] == b"RIFF" and header[8:12] == b"sfbk", f"Bad soundfont: {bank}")
    return {"data": "lib/lv2/calf.lv2/resources", "gtk_rc_edits_original_sha256": edits,
            "compiled_data_root": "/usr/share/calf", "compiled_soundfonts": list(map(os.fsdecode, paths))}


def metadata(bundle):
    """Check all local TTL file references and obtain the expected RDF subjects."""
    for ttl in bundle.rglob("*.ttl"):
        text = ttl.read_text(encoding="utf-8")
        require("/usr/" not in text and "file:" not in text, f"Absolute path in {ttl}")
        for ref in re.findall(r"<([^<>\s]+\.(?:ttl|so))>", text):
            target = (ttl.parent / unquote(ref)).resolve()
            require(target.is_relative_to(bundle) and target.is_file(), f"Missing or external {ref} in {ttl}")
    triples = command("serdi", "-o", "ntriples", bundle / "manifest.ttl")

    def subjects(kind):
        pattern = r"^<([^>]+)> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://lv2plug.in/ns/"
        return sorted(set(re.findall(pattern + kind + r">", triples, re.M)))

    plugins, presets = subjects("lv2core#Plugin"), subjects("ext/presets#Preset")
    require(plugins, f"No plugins in {bundle}")
    return plugins, presets


def elf_info(bundle):
    binaries = {}
    for file in sorted(bundle.rglob("*.so")):
        dyn = command("readelf", "-d", file)
        require("(RPATH)" not in dyn and "(RUNPATH)" not in dyn, f"Review embedded library paths: {file}")
        needed = sorted(re.findall(r"\(NEEDED\).*?\[([^]]+)\]", dyn))
        require(all("/" not in lib for lib in needed), f"Absolute dependency: {file}")
        linkage = command("ldd", file)
        missing = sorted(re.findall(r"^\s*(\S+) => not found", linkage, re.M))
        require(not missing, f"Unresolved dependencies: {file}: {missing}")
        libs = sorted(set(re.findall(r"^\s*(\S+) => /", linkage, re.M)))
        versions = command("readelf", "--version-info", file)
        requirements = {}
        for abi, version in re.findall(r"Name: (GLIBC|GLIBCXX|CXXABI)_([0-9.]+)", versions):
            parts = tuple(map(int, version.split(".")))
            requirements[abi] = max(requirements.get(abi, ()), parts)
        binaries[str(file.relative_to(bundle))] = {
            "needed": needed, "host_libraries": libs,
            "max_required_symbol_versions": {
                abi: ".".join(map(str, parts)) for abi, parts in requirements.items()
            },
        }
    require(binaries, f"No LV2 binary in {bundle}")
    return binaries


def discover(root, bundles):
    """Compare the exact URI set, every DSP path, UI path, and preset with Lilv."""
    lib = C.CDLL("liblilv-0.so.0")
    ptr, string = C.c_void_p, C.c_char_p

    def fn(name, restype, *args):
        f = getattr(lib, "lilv_" + name)
        f.restype, f.argtypes = restype, args
        return f

    world = fn("world_new", ptr)()
    require(world, "Cannot create Lilv world")
    free = fn("node_free", None, ptr)
    new_uri = fn("new_uri", ptr, ptr, string)
    uri = fn("node_as_uri", string, ptr)
    get = fn("plugins_get_by_uri", ptr, ptr, ptr)
    binary = fn("plugin_get_library_uri", ptr, ptr)
    bundle_uri = fn("plugin_get_bundle_uri", ptr, ptr)
    ports = fn("plugin_get_num_ports", C.c_uint, ptr)
    uis = fn("plugin_get_uis", ptr, ptr)
    begin, nxt, end = (fn("uis_begin", ptr, ptr), fn("uis_next", ptr, ptr, ptr),
                       fn("uis_is_end", C.c_bool, ptr, ptr))
    ui_get, ui_bin = fn("uis_get", ptr, ptr, ptr), fn("ui_get_binary_uri", ptr, ptr)
    ui_free = fn("uis_free", None, ptr)
    load = fn("world_load_resource", C.c_int, ptr, ptr)
    ask = fn("world_ask", C.c_bool, ptr, ptr, ptr, ptr)

    def local(node):
        require(node, "Missing LV2 resource URI")
        value = urlsplit(uri(node).decode())
        require(value.scheme == "file" and not value.netloc, f"Nonlocal resource: {value}")
        return Path(unquote(value.path)).resolve(strict=True)

    try:
        option = fn("new_string", ptr, ptr, string)(world, os.fsencode(root))
        fn("world_set_option", None, ptr, string, ptr)(world, b"http://drobilla.net/ns/lilv#lv2-path", option)
        free(option)
        fn("world_load_all", None, ptr)(world)
        collection = fn("world_get_all_plugins", ptr, ptr)(world)
        count = fn("plugins_size", C.c_uint, ptr)(collection)
        expected = sum(len(item["plugins"]) for item in bundles.values())
        require(count == expected, f"Lilv found {count} plugins, expected {expected}")
        label = new_uri(world, b"http://www.w3.org/2000/01/rdf-schema#label")
        port = new_uri(world, b"http://lv2plug.in/ns/lv2core#port")
        for name, item in bundles.items():
            folder = root / name
            interfaces = {}
            for ident in item["plugins"]:
                key = new_uri(world, ident.encode())
                plugin = get(collection, key)
                free(key)
                require(plugin and local(bundle_uri(plugin)) == folder, f"Wrong plugin origin: {ident}")
                dsp = local(binary(plugin))
                require(dsp.is_relative_to(folder) and dsp.is_file() and ports(plugin), f"Invalid DSP: {ident}")
                views = uis(plugin)
                if views:
                    iterator = begin(views)
                    while not end(views, iterator):
                        ui = local(ui_bin(ui_get(views, iterator)))
                        require(ui.is_relative_to(folder) and ui.is_file(), f"External UI: {ident}")
                        interfaces.setdefault(ident, []).append(str(ui.relative_to(folder)))
                        iterator = nxt(views, iterator)
                    ui_free(views)
            for preset in item["presets"]:
                key = new_uri(world, preset.encode())
                loaded = load(world, key) >= 0
                complete = loaded and ask(world, key, label, None) and ask(world, key, port, None)
                free(key)
                require(complete, f"Cannot load preset label and controls: {preset}")
            item["interfaces"] = interfaces
            if name == "lsp-plugins.lv2":
                require(len(interfaces) == len(item["plugins"]), "Incomplete LSP UI set")
        free(label)
        free(port)
        return count
    finally:
        fn("world_free", None, ptr)(world)


def notices(folder, name, info, blockers):
    package = info["package"]
    info["notices"] = []
    folder.mkdir(parents=True, exist_ok=True)
    texts = set(info["licenses"])
    if name == "sapistaEQv2.lv2":
        texts.add("GPL-2.0-or-later")
        blockers.append("EQ10Q: reconcile GPL-2.0-or-later in README with the package license declaration")
    if "LGPL-3.0-or-later" in texts:
        texts.add("GPL-3.0-or-later")
    info["license_documents"] = []
    for identifier in sorted(texts):
        require(re.fullmatch(r"[a-zA-Z0-9._+-]+", identifier), f"Invalid license: {identifier}")
        text = SPDX / (identifier + ".txt")
        if text.is_file():
            shutil.copyfile(text, folder / text.name)
            info["license_documents"].append(text.name)
        else:
            blockers.append(f"{package}: missing license text {identifier}")
    for doc in PACKAGES[name][3]:
        path = Path("/usr/share/doc") / doc
        if path.is_file():
            target = folder / package / path.name
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(path, target)
            info["notices"].append(str(target.relative_to(folder)))
        else:
            blockers.append(f"{package}: missing {doc}")
    if not info["mtree_verified"]:
        blockers.append(f"{package}: unverified installed version and package inventory")
    blockers.append(f"{package}: corresponding source and build recipe for this exact binary not included")
    blockers.append(f"{package}: complete upstream copyright and third-party notices not verified")


def build(out, selection):
    root, share = out / "lib/lv2", out / "share/dawlab"
    bundles, skipped, blockers, limitations = {}, [], [], []
    for name in PACKAGES:
        if selection == "core" and name != "lsp-plugins.lv2":
            continue
        src, dest = LV2 / name, root / name
        if not src.exists() and not src.is_symlink() and name != "lsp-plugins.lv2":
            skipped.append(name)
            continue
        info, hashes = package_info(name)
        extra = (Path("/usr/lib/calf"),) if name == "calf.lv2" else ()
        info["materialized_links"] = copy_files(src, dest, hashes, extra)
        if name == "calf.lv2":
            info["resources"] = calf_assets(dest, hashes)
            limitations.append("Calf DSP embeds /usr/share/calf. Vinyl needs the staged resources mounted at that path or a relocatable rebuild.")
            blockers.append("Calf: verify separate redistribution terms and notices for SoundFonts and artwork")
        if name == "sapistaEQv2.lv2":
            edits = fix_eq_ui(dest)
            info["ttl_edits"] = edits
            if edits:
                limitations.append("EQ10Q: missing optional GTK UIs removed from staged metadata. Use host controls.")
        if name == "lsp-plugins.lv2":
            blockers.append("LSP: check source availability for every plugin against the installed licensing notice")
        info["mtree_verified"] = bool(hashes)
        info["plugins"], info["presets"] = metadata(dest)
        info["binaries"] = elf_info(dest)
        notices(share / "licenses", name, info, blockers)
        bundles[name] = info

    count = discover(root, bundles)
    for name, info in bundles.items():
        if not info["interfaces"]:
            limitations.append(f"{name}: no native LV2 UI provided by the available package")
    limitations.append("System ELF dependencies are not bundled. See needed and host_libraries for each binary.")
    summary = ["DAW Lab · локальная сборка LV2", "Публикация заблокирована. Причины указаны ниже и в lv2.json."]
    for name, info in bundles.items():
        summary.extend(["", f"{name} · {info['package']} {info['version'] or '(версия не проверена)'}",
                        "Лицензии пакета · " + ", ".join(info["licenses"]),
                        "Локальные материалы · " + ", ".join(info["license_documents"] + info["notices"]),
                        "Указатель на исходники · " + info["source_locator_unverified"],
                        "Рецепт сборки · " + info["recipe"]])
    summary.extend(["", "Ссылки приведены для поиска. Исходники и рецепты в комплект не входят.", *blockers])
    (share / "licenses/NOTICE.txt").write_text("\n".join(summary) + "\n", encoding="utf-8")
    files = {}
    for file in sorted(out.rglob("*")):
        require(not file.is_symlink(), f"Unexpected link: {file}")
        if file.is_file():
            files[str(file.relative_to(out))] = {"size": file.stat().st_size, "sha256": sha(file.read_bytes())}
    report = {"schema": 1, "set": selection, "lv2_path": "lib/lv2", "plugins": count,
              "bundles": bundles, "not_installed": skipped, "files": files, "limitations": limitations,
              "publication_ready": False, "publication_blockers": blockers}
    (share / "lv2.json").write_text(json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
                                    encoding="utf-8")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new directory in an existing parent")
    parser.add_argument("--set", choices=["core", "extended"], required=True)
    args = parser.parse_args()
    out = args.out.absolute()
    if ":" in str(out) or ":" in str(out.resolve()):
        parser.error("LV2_PATH cannot contain a colon in a directory name")
    # Establish exclusive ownership before entering the cleanup scope.
    out.mkdir(mode=0o700)
    try:
        report = build(out.resolve(strict=True), args.set)
    except BaseException:
        shutil.rmtree(out)
        raise
    print(f"{args.set}: {report['plugins']} plugins, {len(report['files'])} files. "
          f"Publication blocked. See {out / 'share/dawlab/lv2.json'}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"LV2 bundle failed: {error}")
