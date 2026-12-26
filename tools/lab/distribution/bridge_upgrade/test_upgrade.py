#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline acceptance using the two reviewed archives and an independent runtime copy."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import upgrade as u
from upgrade import b, require


def rejected(call):
    try:
        call()
    except ValueError:
        return
    raise AssertionError("Invalid input accepted")


def check_api(release, actions, commit):
    require(commit["sha"] == release["commit"] and commit["commit"]["tree"]["sha"] == u.TREE,
            "Unexpected upstream source revision")
    for item in release["artifacts"].values():
        matches = [art for art in actions["artifacts"] if art["id"] == item["id"]]
        require(len(matches) == 1, "Missing or duplicate Actions metadata")
        require(all(matches[0].get(k) == v for k, v in item.items() if k != "tar_sha256"),
                "Unexpected workflow or ZIP metadata")


def check_inventory(base, candidate, release):
    before = json.loads(u.read_checked(base / b.MANIFEST, 353265, u.BASE))
    b.verify(base, partial=True)
    result = u.check(candidate)
    after = json.loads((candidate / b.MANIFEST).read_bytes())
    require(not result["complete"] and result["missing_materials"] ==
            ["dxvk:license", "dxvk:source", "wine:source"], "Lost distribution blockers")
    for key in ("dxvk", "vkd3d-proton", "wine"):
        require(after["components"][key] == before["components"][key], "Changed package")
    additions = {str(u.BUILD), str(b.DATA / "sources/yabridge" / release["source"]["name"])}
    require(after["files"].keys() == before["files"].keys() | additions, "Unexpected files")
    mutable = {str(b.DATA / name) for name in ("sources/SOURCES.json", "notices/NOTICE.txt")}
    for rel, prior in before["files"].items():
        if rel not in mutable:
            require(after["files"][rel] == release["files"].get(rel, prior), f"Changed file: {rel}")
        require(not (base / rel).samefile(candidate / rel), f"Shared inode: {rel}")
    require(sum(key.startswith("runtime/wine/") for key in after["files"]) == 1799, "Wine inventory")
    ctl = (candidate / u.PREFIX / "yabridgectl").read_bytes()
    require(ctl.count(b"/home/") == ctl.count(b"/home/.cargo/registry/src/") == 84,
            "Recheck the home_reference audit finding for yabridgectl")
    print("PASS 1799 Wine files and all graphics DLLs unchanged, separate files, release blockers retained")


def negative_checks(base, candidate, archives, tmp):
    fake = tmp / "bad"
    fake.mkdir()
    artifact = fake / "yabridge.zip"
    raw = (archives / artifact.name).read_bytes()
    artifact.write_bytes(bytes([raw[0] ^ 1]) + raw[1:])
    rejected(lambda: u.payload(fake, "yabridge", u.release()))
    (fake / "yabridgectl.zip").symlink_to(archives / "yabridgectl.zip")
    rejected(lambda: u.payload(fake, "yabridgectl", u.release()))

    # Test checks below the outer ZIP pin with an in-memory copy of the input contract.
    for field, value in (("mode", 0o644), ("sha256", "0" * 64), ("size", 0)):
        info = u.release()
        info["files"][u.PREFIX + "libyabridge-vst3.so"][field] = value
        rejected(lambda: u.payload(archives, "yabridge", info))
    info = u.release()
    info["artifacts"]["yabridgectl"]["tar_sha256"] = "0" * 64
    rejected(lambda: u.payload(archives, "yabridgectl", info))

    # Mutations only in a private synthetic snapshot, never the input candidate.
    dst = tmp / "synthetic"
    for rel in (u.BUILD, b.MANIFEST, b.CHECKSUM):
        b.copy_file(candidate / rel, dst / rel, candidate)
    doc = json.loads((dst / b.MANIFEST).read_bytes())
    doc["components"]["yabridge"]["version"] = "5.1.1-10"
    u.save(dst / b.MANIFEST, doc)
    b.write(dst / b.CHECKSUM, b.digest(dst / b.MANIFEST) + "  runtime.json\n")
    rejected(lambda: u.check(dst))
    rejected(lambda: u.upgrade(base, dst, archives, None))
    rejected(lambda: u.upgrade(base, base / "nested", archives, None))
    rejected(lambda: u.upgrade(base, tmp / "never-created", fake, None))
    require(not (tmp / "never-created").exists(), "Failed build published a partial result")
    require(not list(tmp.glob(".bridge-*")), "Failed build leaked a stage")
    print("PASS damaged ZIP, archive link, mode, size, hash, mixed revision, output overlap, staging failure")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("base", "runtime", "archives", "scratch"):
        parser.add_argument("--" + key, type=lambda s: Path(s).resolve(strict=True), required=True)
    parser.add_argument("--actions", type=Path, help="saved Actions artifacts API response")
    parser.add_argument("--commit", type=Path, help="saved commit API response")
    args = parser.parse_args()
    require(bool(args.actions) == bool(args.commit), "Supply both API snapshots or neither")
    release = u.release()
    if args.actions:
        actions = json.loads(args.actions.read_bytes())
        commit = json.loads(args.commit.read_bytes())
        check_api(release, actions, commit)
        actions["artifacts"] = [dict(art, digest="sha256:" + "0" * 64) for art in actions["artifacts"]]
        rejected(lambda: check_api(release, actions, commit))
        print("PASS commit, source tree, both upstream Actions artifacts and negative digest control")
    for name in release["artifacts"]:
        for rel, raw in u.payload(args.archives, name, release).items():
            require(raw == (args.runtime / rel).read_bytes(), "Installed bytes differ from upstream")
    check_inventory(args.base, args.runtime, release)
    require(not any(args.scratch.is_relative_to(p) for p in (args.base, args.runtime, args.archives)),
            "Use a separate scratch directory")
    with tempfile.TemporaryDirectory(dir=args.scratch, prefix=".bridge-test-") as work:
        negative_checks(args.base, args.runtime, args.archives, Path(work))


if __name__ == "__main__":
    main()
