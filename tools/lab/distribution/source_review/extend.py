#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Make a separate second-generation Studio 61 source review. Offline and data-only."""
import argparse
import configparser
import json
from pathlib import Path
import re
import sys
import tarfile
import tempfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from source_review import prepare as base
from source_review import receipts
from source_review.prepare import DATA, checked, clean, digest, regular, require, write

INPUTS = "70455adf689eded844b02067a2dfff44f9d2d37cddffc9e07fbfca0b20af729c"
KIT = "66bb8cd514bd37c26b4be681102997d21d3c5c1b87f413771dc57cfa2cc4bb39"
GAPS = {
    "authenticity": ["arch_package_and_wine_tag_signatures", "debian_dsc_signature", "studio_signature"],
    "source": ["dxvk_bin_recipe_and_dll_correspondence", "yabridgectl_cargo_sources",
               "calf_distribution_assets", "fork_and_other_components"],
    "review": ["sdk_and_dependency_terms", "notices_and_credits", "archive_privacy", "independent_rebuilds"],
}


def encoded(data):
    return (json.dumps(data, indent=2, sort_keys=True) + "\n").encode()


def files_and_revisions(path, commit, nested=False):
    """Check PAX commit, compute Git blob IDs and retain only the .gitmodules text."""
    with tarfile.open(path, "r|gz") as archive:
        require(archive.pax_headers.get("comment") == commit, f"Wrong revision in {path.name}")
        root = archive.next()
        require(root.isdir() and len(clean(root.name).parts) == 1, "Invalid archive root")
        blobs, modules = {}, None
        for item in archive:
            name = clean(item.name).relative_to(root.name)
            if item.isdir():
                continue
            require(item.isfile() and name not in blobs, "Unsupported Git archive entry")
            data = archive.extractfile(item).read()
            mode = b"100755" if item.mode & 0o111 else b"100644"
            blobs[name] = mode, base.vk.git_object(b"blob", data)
            if name.as_posix() == ".gitmodules":
                require(not nested, "Nested submodule needs a separate review")
                modules = data.decode()
    require(blobs, "Empty source archive")
    return blobs, modules


def recursive(source, project, name):
    metadata = json.loads((source / (project + "-recursive.json")).read_bytes())
    require(not metadata["truncated"], "Incomplete Git tree receipt")
    entries = metadata["tree"]
    blobs, modules = files_and_revisions(source / name, metadata["sha"])
    expected = {clean(x["path"]): (x["mode"].encode(), bytes.fromhex(x["sha"]))
                for x in entries if x["type"] == "blob"}
    require(blobs == expected and modules, "Git file, contents or mode mismatch")
    links = {x["path"]: x["sha"] for x in entries if x["type"] == "commit" and x["mode"] == "160000"}
    config = configparser.ConfigParser(interpolation=None)
    config.read_string(modules)
    repos = {config[k]["path"]: config[k]["url"].removesuffix(".git") for k in config.sections()}
    require(set(repos) == set(links), "Missing gitlinks")
    submodules = {}
    for path, commit in links.items():
        repo = repos[path]
        archive = repo.rsplit("/", 1)[1] + "-" + commit + ".tar.gz"
        files, _ = files_and_revisions(source / archive, commit, nested=True)
        submodules[path] = {"repo": repo, "revision": commit, "archive": archive,
                            "observed_tree": base.vk.git_tree(files)}
        blobs[clean(path)] = (b"160000", bytes.fromhex(commit))
    return {"archive": name, "revision": metadata["sha"], "verified_blobs": len(expected),
            "observed_tree": base.vk.git_tree(blobs), "gitlinks": submodules}


def cargo_plan(root):
    path = root / "evidence" / DATA / "sources/yabridge/yabridge-7529c2d6-source.tar.gz"
    with tarfile.open(path) as archive:
        lock = archive.extractfile("yabridge-" + base.bridge.release()["commit"] + "/Cargo.lock")
        packages = tomllib.loads(lock.read().decode())["package"]
    crates, git = {}, {}
    for package in packages:
        source = package.get("source")
        if not source:
            continue
        name, version = package["name"], package["version"]
        if source == "registry+https://github.com/rust-lang/crates.io-index":
            filename = f"{name}-{version}.crate"
            require(re.fullmatch(r"[a-f0-9]{64}", package["checksum"]) and filename not in crates,
                    "Unknown Cargo checksum")
            crates[filename] = {"sha256": package["checksum"],
                                "candidate": f"https://static.crates.io/crates/{name}/{filename}"}
        else:
            require(source.startswith("git+https://github.com/nicokoch/reflink?rev="), "Unknown dependency")
            git[name] = source
    require(len(crates) == 138 and len(git) == 1, "Unexpected lockfile")
    return {"registry": crates, "git": git, "downloaded": False, "scope": "Cargo.lock, all targets"}


def bridge_wraps(root, original):
    source = root / "materials"
    result = {}
    for name, revision in original["yabridge"]["wraps"].items():
        if name == "vst3":
            require(revision == "v3.7.7_build_19-patched", "Wrong VST3 revision")
            result[name] = recursive(source, name, "vst3sdk-" + revision + ".tar.gz")
            continue
        path = (root / "yabridge/tomlplusplus-3.4.0.tar.gz" if name == "tomlplusplus"
                else source / (name + "-" + revision + ".tar.gz"))
        blobs, modules = files_and_revisions(path, revision)
        # function2's optional test/googletest is not an implicit recursive wrap.
        if modules:
            require(name == "function2" and "test/googletest" in modules, "Unexpected .gitmodules")
        result[name] = {"revision": revision, "archive": path.name, "sha256": digest(path),
                        "regular_files": len(blobs), "optional_test_submodule": bool(modules)}
    require(len(result) == 7, "Missing yabridge wrap")
    return result


def read_pins():
    return json.loads(checked(base.HERE / "inputs-2.json", INPUTS))


def assemble(root, previous, locations, pins):
    # Only copy attested bytes from the original kit, preserving its inventory as evidence.
    old = checked(previous / "SHA256SUMS", base.KIT)
    for line in old.decode().splitlines():
        name = clean(line[66:])
        write(root, name, checked(previous / name, line[:64]))
    (root / "evidence.json").rename(root / "evidence/version-1.json")
    write(root, "evidence/version-1.SHA256SUMS", old)
    original = json.loads((root / "evidence/version-1.json").read_bytes())
    source = root / "materials"
    for category, entries in pins.items():
        for name, pin in entries.items():
            path = regular(locations[category] / name)
            require(path.stat().st_size <= 100 * 1024**2 and digest(path) == pin, f"Wrong input: {name}")
            if category in ("headers", "publications"):
                write(source, name, path.read_bytes())
                require(digest(source / name) == pin, f"Changed input: {name}")
    write(root, "inputs-2.json", encoded(pins))
    write(root, "cargo-plan.json", encoded(cargo_plan(root)))
    write(root, "lsp-uris.json", encoded(receipts.lsp_uris(root, source)))
    with tarfile.open(source / "dxvk-2.7.1.tar.gz") as tar:
        write(root, "notices/dxvk/LICENSE", tar.extractfile("dxvk-2.7.1/LICENSE").read())
        write(root, "notices/dxvk/openvr/LICENSE", tar.extractfile("dxvk-2.7.1/include/openvr/LICENSE").read())
    report = {
        "schema": 2, "publication_ready": False, "private_only": True, "open_checks": GAPS,
        "open_check_count": sum(map(len, GAPS.values())), "base_sha256": base.KIT,
        "studio_manifest": base.STUDIO, "versions": original["versions"],
        "arch": receipts.arch_receipts(root, locations["arch"], source, pins["arch"]),
        "debian": receipts.debian(root, source, locations["debian"] / "gtkmm.deb"),
        "recipes": receipts.recipe_sources(source),
        "wraps": bridge_wraps(root, original), "dxvk": recursive(source, "dxvk", "dxvk-2.7.1.tar.gz"),
        "lsp_descriptors": 198, "cargo_unstaged": {"registry": 138, "git": 1},
    }
    write(root, "evidence.json", encoded(report))
    write(root, "SHA256SUMS", base.inventory(root))


def verify(root):
    require(checked(root / "SHA256SUMS", KIT) == base.inventory(root), "Changed review")


def prepare(previous, headers, publications, arch, debian, out):
    if sys.version_info < (3, 14):
        raise ValueError("Python 3.14+ with zstd support required for Arch package inspection")
    locations = {"headers": headers, "publications": publications, "arch": arch, "debian": debian}
    require(not out.exists() and not out.is_symlink(), "Use a new private destination")
    require(all(not out.resolve().is_relative_to(p.resolve()) for p in (previous, *locations.values())),
            "Destination overlaps input")
    base.verify(previous)
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".review-2-") as tmp:
        root = Path(tmp).resolve() / "kit"
        root.mkdir(mode=0o700)
        assemble(root, previous, locations, read_pins())
        verify(root)
        require(not out.exists() and not out.is_symlink(), "Destination appeared during assembly")
        root.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", type=Path)
    names = ("base", "headers", "publications", "arch", "debian", "out")
    for name in names:
        parser.add_argument("--" + name, type=Path)
    args = parser.parse_args()
    inputs = [getattr(args, name) for name in names]
    if args.verify and not any(inputs):
        verify(args.verify)
    elif all(inputs) and not args.verify:
        prepare(*inputs)
    else:
        parser.error("Use --verify KIT or --base DIR --headers DIR --publications DIR "
                     "--arch CACHE --debian DIR --out NEW_DIR")
    print(f"Verified private inventory {KIT}. publication_ready=false")


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, tarfile.TarError) as error:
        sys.exit(f"Review failed: {error}")
