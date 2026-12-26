#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage private third-party sources for Studio 62 from pinned local evidence."""
import argparse
from collections import Counter
import json
from pathlib import Path
import sys
import tarfile
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cargo62
import editor62
from verify62 import DATA, HERE, checked, clean, digest, encoded, inventory, regular, require, sha, verify, write

BASE = "66bb8cd514bd37c26b4be681102997d21d3c5c1b87f413771dc57cfa2cc4bb39"
BUILD = "4e7deb503b1c1edd1a1bc3847efdfd24610c509fab0d386a2bc09e429bdbde2d"
CARGO_IDS = "9110f8449666bf21e0a4f48156e17811c057fed7f591c4533a9f4746700d2049"
LOGS = {"check-deesser-62a.log": "eadb25f76a27ea5c74f7902df0ea6b3414df245da15c66da51a3a4d76bfa0e86",
        "check-calf-62d.log": "e96c4fe78ab61f6ecdc4be1a734d5ea96b0079c0a627ec8dfa560751babcd7b7"}
AUDIT = "401ad56906ee871115d2dd10f07986ae9ce222886264387ac80f1956b4b2e5af"
KIT = "4b15a89066521ea54ec89e5280e851bce130a3a33e62b0aec49a520ea35856e2"
GAPS = {
    "source": ["dxvk_bin_recipe_and_dll_correspondence", "calf_distribution_assets", "fork_and_other_components"],
    "authenticity": ["arch_package_and_wine_tag_signatures", "debian_dsc_signature", "studio_signature"],
    "review": ["sdk_and_dependency_terms_including_prebuilt_crate_members",
               "notices_and_credits", "archive_privacy", "independent_rebuilds_except_deesser_editor"],
}
BRIDGE = "evidence/" + DATA + "sources/yabridge/yabridge-7529c2d6-source.tar.gz"


def studio_files(studio, previous):
    require(studio.absolute() == studio.resolve(), "Use a canonical Studio path")
    pins = editor62.manifest(studio)
    seen, links = set(), 0
    for path in studio.rglob("*"):
        key = path.relative_to(studio).as_posix()
        if path.is_symlink():
            require(not path.readlink().is_absolute() and path.resolve().is_relative_to(studio.resolve())
                    and path.is_file(), "External link or linked directory")
            links += 1
        elif path.is_dir() or key == "SHA256SUMS":
            continue
        require(key in pins and digest(path.resolve()) == pins[key], f"Changed Studio file: {key}")
        seen.add(key)
    require(set(pins) == seen and links == 48, "Studio inventory differs")
    baseline = (previous / "evidence/SHA256SUMS").read_text()
    old = {line[66:]: line[:64] for line in baseline.splitlines()}
    changed = {key for key, pin in old.items() if pins.get(key) != pin}
    added = set(pins) - set(old)
    require(changed == {DATA + "editors/README.md", "lib/ardour9/libardour.so",
                        "lib/ardour9/libardour.so.3", "lib/ardour9/libardour.so.3.0.0"}
            and len(added) == 69 and all(q.startswith(editor62.EDITOR) for q in added),
            "Unexpected change from Studio 61")
    return pins, {"verified": len(seen), "relative_file_links": links, "deesser_additions": len(added),
                  "changes_from_61": sorted(changed), "unchanged_from_61": len(old) - len(changed)}


def stage_editors(studio, root, previous, proof):
    pins, delta = studio_files(studio, previous)
    recipe = editor62.recipes()
    for path, data in recipe.items():
        write(root, "studio62/recipes/" + path, data)
    _, _, expected, elfs = editor62.inputs(studio, recipe)
    build = checked(proof, BUILD)
    result = json.loads(build)
    require(result["studio"] == editor62.STUDIO and result["elf_sha256"] == elfs
            and result["equal_files_including_receipt"] == len(expected), "Wrong GUI rebuild")
    write(root, "studio62/rebuild.json", build)
    write(root, "studio62/SHA256SUMS", checked(studio / "SHA256SUMS", editor62.STUDIO))
    readme = DATA + "editors/README.md"
    require(sha(recipe["tools/lab/ui_peer/README-editors.md"]) == pins[readme], "Wrong editor README")
    write(root, "studio62/" + readme, checked(studio / readme, pins[readme]))
    counts = {}
    for name in ("calf", "deesser", "eq10q"):
        prefix = DATA + "editors/" + name + "/"
        raw = checked(studio / prefix / "overlay.json", pins[prefix + "overlay.json"])
        spec = json.loads(raw)
        counts[spec["plugin"]] = len(spec["files"])
        for path, pin in spec["files"].items():
            require(pins[prefix + path] == pin, "Editor receipt mismatch")
            if "/" not in path:
                write(root, "studio62/" + prefix + path, checked(studio / prefix / path, pin))
        write(root, "studio62/" + prefix + "overlay.json", raw)
    return {"files": delta, "overlay_payload_counts": counts, "deesser_elf": elfs,
            "rebuild_sha256": BUILD, "recipe_revision": editor62.SNAPSHOT}


def cargo_nodes(metadata):
    require(regular(metadata).stat().st_size < 16 * 1024**2, "Excessive metadata")
    data = json.loads(metadata.read_bytes())
    ids = sorted(p["id"] for p in data["packages"])
    require(len(ids) == 140 and sorted(p["id"] for p in data["resolve"]["nodes"]) == ids
            and sha(("\n".join(ids) + "\n").encode()) == CARGO_IDS, "Wrong Cargo resolution")
    return ids


def stage_cargo(root, cargo, metadata):
    bridge = root / "inherited61" / BRIDGE
    plan, lines = cargo62.plan(bridge)
    write(root, "cargo-urls.tsv", lines)
    members = Counter()
    for filename, raw, _, files, _ in cargo62.sources(bridge, cargo):
        write(root, "cargo/" + filename, raw)
        for name in files:
            suffix = Path(name).suffix.lower()
            if suffix in (".dll", ".a", ".exe", ".lib", ".so", ".dylib"):
                members[suffix] += 1
    ids = cargo_nodes(metadata)
    write(root, "studio62/cargo-ids.json", encoded(ids))
    return {"archives": len(plan), "registry_sha256": 138, "git_pax_and_archive_sha256": 1,
            "resolved_packages": len(ids), "compiled": False, "prebuilt_name_suffixes": dict(members)}


def stage_reports(root, reports):
    checks = {}
    for name, pin in LOGS.items():
        log = checked(reports / name, pin)
        # Keep the test assertions only, never the environment or full diagnostic output.
        lines = [line for line in log.decode().splitlines() if line.startswith("PASS ")]
        require(len(lines) == (22 if "deesser" in name else 16), "Unexpected test record")
        checks[name] = {"log_sha256": pin, "observed_lines": lines}
    write(root, "studio62/prior-tests.json", encoded(checks))
    audit = json.loads(checked(reports / "audit-62.json", AUDIT))
    return {"previous_logs": LOGS, "audit_sha256": AUDIT, "audit_counts": audit["counts"],
            "reran_gui": False}


def prepare(previous, studio, cargo, metadata, reports, proof, out):
    require(not out.exists() and not out.is_symlink(), "Use a new private destination")
    require(all(not out.resolve().is_relative_to(p.resolve()) for p in (previous, studio, cargo)),
            "Output overlaps inputs")
    verify(previous, BASE)
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".review62-") as tmp:
        root = Path(tmp).resolve() / "kit"
        root.mkdir(mode=0o700)
        inherited = root / "inherited61"
        inherited.mkdir(mode=0o700)
        sums = checked(previous / "SHA256SUMS", BASE)
        for line in sums.decode().splitlines():
            path = clean(line[66:])
            write(inherited, path, checked(previous / path, line[:64]))
        write(inherited, "SHA256SUMS", sums)
        verify(inherited, BASE)
        for name in ("verify62.py", "editor62.py", "recipes-62.json", "cargo62.py"):
            write(root, "tools/" + name, regular(HERE / name).read_bytes())
        report = {"schema": 3, "private_only": True, "publication_ready": False,
                  "inherited_review": BASE, "studio_manifest": editor62.STUDIO,
                  "open_checks": GAPS, "open_check_count": sum(map(len, GAPS.values())),
                  "studio": stage_editors(studio, root, inherited, proof),
                  "cargo": stage_cargo(root, cargo, metadata),
                  "reference": stage_reports(root, reports)}
        write(root, "evidence.json", encoded(report))
        write(root, "SHA256SUMS", inventory(root))
        verify(root, KIT)
        require(not out.exists() and not out.is_symlink(), "Destination appeared during preparation")
        root.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", type=Path)
    names = ("base", "studio", "cargo", "metadata", "reports", "proof", "out")
    for name in names:
        parser.add_argument("--" + name, type=Path)
    args = parser.parse_args()
    inputs = [getattr(args, name) for name in names]
    if args.verify and not any(inputs):
        verify(args.verify, KIT)
    elif all(inputs) and not args.verify:
        prepare(*inputs)
    else:
        parser.error("Use --verify KIT or --base DIR --studio DIR --cargo DIR --metadata JSON "
                     "--reports DIR --proof JSON --out NEW_DIR")
    print(f"Verified Studio 62 private materials {KIT}. publication_ready=false")


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, tarfile.TarError) as error:
        sys.exit(f"Review failed: {error}")
