#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private, data-only source review for DAW Lab Linux 61, offline."""
import argparse
import configparser
import difflib
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[3]
sys.path.insert(0, str(HERE.parent))
from bridge_upgrade import upgrade as bridge
from bundle_wine import clean, digest, require
from vkd3d import prepare as vk

STUDIO = "94ee3cbd90feea4e71f0f44ea317d078d3fdce5889a938e486483bfadce68180"
RECIPES = "24840ea5e1264a31b3701973f9936d2d6f5c921177489932cb03976af094e2a0"
SNAPSHOT = "e1d6e1b5ab02bd1ff08066c61c7137738ede0590"
TOML = "8517f65938a4faae9ccf8ebb36631a38c1cadfb5efa85d9a72e15b9e97d25155"
KIT = "671b75c81b2dc06d3658b71ba5785806c7d1049cb69f32cfd6dcc49c907a7fe3"
DATA = "share/dawlab/"
LV2 = "lib/ardour9/LV2/"
GAPS = {
    "wine": ["upstream", "staging_patches", "distribution_recipe", "notices"],
    "dxvk": ["project_license", "sources", "distribution_recipe"],
    "yabridge": ["remaining_wraps", "cargo_dependencies", "rebuild"],
    "vkd3d-proton": ["rebuild", "notices_review"],
    "calf.lv2": ["distribution_assets", "editor_rebuild"],
    "sapistaEQv2.lv2": ["dsp_sources_and_recipe", "license_version", "archive_privacy", "editor_rebuild"],
    "gtkmm": ["private_library_sources", "packaging"],
    "lsp-plugins.lv2": ["plugin_source_coverage", "distribution_recipe"],
    "other": ["exact_fork_and_other_components_out_of_scope"],
}


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def regular(path):
    require(path.absolute() == path.resolve() and path.is_file(), f"Not a regular file: {path.name}")
    return path


def checked(path, expected):
    require(regular(path).stat().st_size <= 64 * 1024**2, "Oversized source material")
    data = path.read_bytes()
    require(sha(data) == expected, f"Unexpected SHA-256: {path.name}")
    return data


def recipe(name, expected):
    """Keep 61 reproducible when a later Studio release changes a build recipe."""
    pins = json.loads(checked(HERE / "recipes.json", RECIPES))
    require(pins.get(name) == expected, "Recipe is not in the reviewed set")
    path = REPO / clean(name)
    if path.exists() or path.is_symlink():
        if digest(regular(path)) == expected:
            return checked(path, expected)
    # Read a local blob only. No checkout, filters, fetching or option inheritance.
    result = subprocess.run(
        ["/usr/bin/git", "--no-lazy-fetch", "--no-replace-objects", "-c", "protocol.allow=never",
         "cat-file", "blob", SNAPSHOT + ":" + name],
        cwd=REPO, env={"PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
                       "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_OPTIONAL_LOCKS": "0"},
        stdin=subprocess.DEVNULL, capture_output=True, check=False)
    require(result.returncode == 0 and sha(result.stdout) == expected,
            f"Missing or mismatched Studio 61 recipe in Git: {name}")
    return result.stdout


def write(root, name, data):
    path = root / clean(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(data)
    path.chmod(0o600)


def inventory(root):
    require(root.is_dir() and not root.is_symlink() and (root.stat().st_mode & 0o777) == 0o700,
            "Expected private directory")
    entries = []
    for path in sorted(root.rglob("*"), key=lambda p: p.as_posix()):
        require(not path.is_symlink(), "Unexpected symlink")
        if path.is_dir() or path == root / "SHA256SUMS":
            continue
        require(regular(path).stat().st_mode & 0o777 == 0o600, "Unexpected file permissions")
        entries.append(f"{digest(path)}  {path.relative_to(root).as_posix()}\n")
    return "".join(entries).encode()


def verify(root):
    expected = checked(root / "SHA256SUMS", KIT)
    require(expected == inventory(root), "Review inventory changed")


def validate_studio(studio):
    sums = checked(studio / "SHA256SUMS", STUDIO)
    pins = {line[66:]: line[:64] for line in sums.decode().splitlines()}
    scopes = ["runtime/", DATA + "editors/", DATA + "sources/", DATA + "notices/", DATA + "licenses/",
              LV2 + "calf.lv2/", LV2 + "sapistaEQv2.lv2/", LV2 + "lsp-plugins.lv2/"]
    selected = {q for q in pins if q.startswith(tuple(scopes))}
    actual = set()
    for prefix in scopes:
        folder = studio / prefix
        require(folder.is_dir() and folder.absolute() == folder.resolve(), "Untrusted component directory")
        for path in folder.rglob("*"):
            require(not path.is_symlink(), "Link inside component directory")
            if not path.is_dir():
                actual.add(path.relative_to(studio).as_posix())
    require(actual == selected, "Unexpected or missing component files")
    selected.update([DATA + "runtime.json", DATA + "lv2.json"])
    for q in sorted(selected):
        require(digest(regular(studio / q)) == pins[q], f"Changed Studio file: {q}")
    return {q: pins[q] for q in sorted(selected)}


def verify_receipts(studio, pins):
    docs = studio / DATA
    runtime = json.loads((docs / "runtime.json").read_bytes())
    lv2 = json.loads((docs / "lv2.json").read_bytes())
    for receipt in (runtime, lv2):
        for path, meta in receipt["files"].items():
            q = path.replace("lib/lv2/", LV2, 1)
            require(pins[q] == meta["sha256"] and (studio / q).stat().st_size == meta["size"],
                    f"Receipt mismatch: {q}")
    overlays = {}
    for plugin in ("calf", "eq10q"):
        prefix = DATA + "editors/" + plugin + "/"
        overlay = overlays[plugin] = json.loads((studio / prefix / "overlay.json").read_bytes())
        for q, expected in overlay["files"].items():
            require(pins[prefix + q] == expected, "Editor receipt mismatch")
    return runtime, lv2, overlays


def vkd3d(docs, pins):
    # Rebuild nested Git trees in memory, including gitlinks and executable bits.
    source = docs / "sources" / vk.NAME / vk.SOURCE
    licenses = docs / "notices" / vk.NAME / "LICENSES"
    evidence = json.loads((licenses / "provenance.json").read_bytes())
    require(all(evidence[k] == v for k, v in vk.REVIEW.items()), "Changed provenance")
    for name, value in vk.REVIEW["x64"].items():
        require(pins["runtime/vkd3d-proton/x64/" + name] == value, "Changed VKD3D DLL")
    modules = vk.REVIEW["sources"]
    folders = {PurePosixPath(m["path"]): m for m in modules.values()}
    trees = {folder: vk.links(modules, folder) for folder in folders}
    count = 0
    with tarfile.open(source, "r|gz") as archive:
        for entry in archive:
            path = clean(entry.name).relative_to(vk.ROOT)
            folder = next(d for d in path.parents if d in folders)
            rel = path.relative_to(folder)
            require(entry.isfile() and rel not in trees[folder], "Unexpected source entry")
            data = archive.extractfile(entry).read()
            mode = b"100755" if entry.mode & 0o111 else b"100644"
            trees[folder][rel] = mode, vk.git_object(b"blob", data)
            count += 1
            if path.name.startswith(("LICENSE", "COPYING", "NOTICE", "AUTHORS")) or "LICENSES" in path.parts:
                notice = licenses / folders[folder]["archive"].removesuffix(".src.tar.gz") / rel
                require(notice.read_bytes() == data, "Wrong notice")
    for folder, mod in folders.items():
        require(vk.git_tree(trees[folder]) == mod["tree"], "Wrong source tree")
    return {"git_trees": len(trees), "regular_files": count, "sha256": digest(source)}


def bridge_sources(studio, runtime, toml, out):
    info = bridge.release()
    require(checked(studio / bridge.BUILD, bridge.REVIEW), "Missing bridge build receipt")
    require(info["files"] == {p: m for p, m in runtime["files"].items() if p.startswith(bridge.PREFIX)},
            "Unexpected yabridge binaries")
    raw = bridge.source_bytes(studio / DATA / "sources/yabridge" / info["source"]["name"], info)
    wraps = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as archive:
        for entry in archive:
            path = clean(entry.name).relative_to("yabridge-" + info["commit"])
            if path.as_posix() == "COPYING":
                write(out, "yabridge/COPYING", archive.extractfile(entry).read())
            elif path.suffix == ".wrap":
                config = configparser.ConfigParser(interpolation=None)
                config.read_string(archive.extractfile(entry).read().decode())
                wraps[path.stem] = config["wrap-git"]["revision"]
    data = checked(toml, TOML)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        require(archive.pax_headers.get("comment") == wraps["tomlplusplus"], "Wrong toml++ version")
    write(out, "yabridge/tomlplusplus-3.4.0.tar.gz", data)
    return {"commit": info["commit"], "git_tree": bridge.TREE, "binary_count": len(info["files"]),
            "wraps": wraps, "candidate_wraps": {"tomlplusplus": TOML}}


def calf_sources(docs, bundle, overlay):
    source = docs / "licenses/calf/recipe/source.tar.gz"
    actual = {}
    with tarfile.open(source, "r|gz") as archive:
        for entry in archive:
            name = clean(entry.name).as_posix()
            require(entry.isfile() and name not in actual and name in bundle["source_members"],
                    "Unexpected Calf source entry")
            raw = archive.extractfile(entry).read()
            actual[name] = {"size": len(raw), "sha256": sha(raw)}
            if name.endswith((".py", ".patch")):
                require(raw == recipe("tools/lab/distribution/" + Path(name).name, sha(raw)),
                        "Calf recipe differs")
    require(actual == bundle["source_members"], "Changed Calf source members")
    require(actual["source/calf-0.90.9.tar.gz"]["sha256"] == overlay["source"], "Calf GUI source mismatch")
    return {"sha256": digest(source), "members": len(actual), "dsp_and_editor_source": overlay["source"]}


def original_ttl(delivered, upstream, expected):
    # Only accept a byte-for-byte reconstruction attested by the original receipt.
    marker = b"##LV2 plugin binary"
    gui = upstream[upstream.index(b"##LV2 GUI extension"):upstream.index(marker)]
    refs = [line for line in upstream.splitlines(True) if b"guiext:ui " in line]
    require(len(refs) == 1 and delivered.count(marker) == 1, "Unrecognized EQ10Q metadata")
    lines = delivered.replace(marker, gui + marker).splitlines(True)
    for i in range(len(lines)):
        restored = b"".join(lines[:i] + refs + lines[i:])
        if sha(restored) == expected:
            return restored
    raise ValueError("EQ10Q original metadata could not be verified")


def eq_sources(studio, bundle, overlay, eq, out):
    raw = checked(eq, overlay["source"])
    write(out, "eq10q/eq10q-ui-source.tar.gz", raw)
    edits = bundle["ttl_edits"]
    patch, seen = [], set()
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as archive:
        for name, meta in sorted(edits.items()):
            entry = archive.getmember("eq10q-eq10q/" + name)
            require(entry.isfile(), "Non-file TTL entry")
            path = LV2 + "sapistaEQv2.lv2/" + name
            deployed = (studio / path).read_bytes()
            original = original_ttl(deployed, archive.extractfile(entry).read(), meta["original_sha256"])
            write(out, "eq10q/original/" + name, original)
            write(out, "eq10q/delivered/" + name, deployed)
            patch.extend(difflib.diff_bytes(difflib.unified_diff, original.splitlines(True),
                                           deployed.splitlines(True), b"a/" + name.encode(), b"b/" + name.encode()))
            seen.add(name)
    require(len(seen) == 17, "Expected 17 verified changes")
    write(out, "eq10q/metadata.patch", b"".join(patch))
    return {"editor_source": overlay["source"], "verified_original_ttl": len(seen), "dsp_verified": False}


def prepare(studio, eq, toml, out):
    require(not out.exists() and not out.is_symlink(), "Destination must be new")
    require(not out.resolve().is_relative_to(studio.resolve()), "Destination inside Studio")
    pins = validate_studio(studio)
    runtime, lv2, overlays = verify_receipts(studio, pins)
    docs = studio / DATA
    recipes = json.loads(checked(HERE / "recipes.json", RECIPES))
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".review-") as tmp:
        root = Path(tmp).resolve()
        source = root / "source"
        source.mkdir(mode=0o700)
        for q, pin in recipes.items():
            write(source, "recipes/" + q, recipe(q, pin))
        for q, pin in pins.items():
            if q.startswith(DATA) and "/lv2/" not in q:
                write(source, "evidence/" + q, checked(studio / q, pin))
        write(source, "evidence/SHA256SUMS", checked(studio / "SHA256SUMS", STUDIO))
        bundles = lv2["bundles"]
        report = {
            "schema": 1, "publication_ready": False, "private_only": True, "open_checks": GAPS,
            "studio_manifest": STUDIO, "checked_studio_files": len(pins), "recipes": recipes,
            "versions": {p: v["version"] for p, v in {**runtime["components"], **bundles}.items()},
            "plugins": {p: len(v["plugins"]) for p, v in bundles.items()},
            "yabridge": bridge_sources(studio, runtime, toml, source),
            "vkd3d-proton": vkd3d(docs, pins),
            "calf": calf_sources(docs, bundles["calf.lv2"], overlays["calf"]),
            "eq10q": eq_sources(studio, bundles["sapistaEQv2.lv2"], overlays["eq10q"], eq, source),
        }
        write(source, "evidence.json", (json.dumps(report, indent=2, sort_keys=True) + "\n").encode())
        write(source, "SHA256SUMS", inventory(source))
        verify(source)
        require(not out.exists() and not out.is_symlink(), "Destination appeared during staging")
        source.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--studio", type=Path)
    parser.add_argument("--eq-source", type=Path)
    parser.add_argument("--toml-source", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--verify", type=Path)
    args = parser.parse_args()
    inputs = (args.studio, args.eq_source, args.toml_source, args.out)
    if args.verify and not any(inputs):
        verify(args.verify)
    elif all(inputs) and not args.verify:
        prepare(*inputs)
    else:
        parser.error("Use --verify DIR or --studio DIR --eq-source FILE --toml-source FILE --out NEW_DIR")
    print(f"Verified private inventory {KIT}. publication_ready=false")


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, tarfile.TarError) as error:
        sys.exit(f"Review failed: {error}")
