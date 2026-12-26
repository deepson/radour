# SPDX-License-Identifier: GPL-3.0-or-later
"""Read Cargo metadata from stdin. Emit dependency notices without local paths."""
import csv
import json
import sys
from pathlib import Path


def inventory(data):
    members = set(data["workspace_members"])
    used = {node["id"] for node in data["resolve"]["nodes"]}
    root = Path(data["workspace_root"])
    for package in data["packages"]:
        if package["id"] in members or package["id"] not in used:
            continue
        name, version = package["name"], package["version"]
        location = package["source"]
        if location is None:
            location = "rust-daw/" + Path(package["manifest_path"]).parent.relative_to(root).as_posix()
        elif location == "registry+https://github.com/rust-lang/crates.io-index":
            location = f"https://crates.io/crates/{name}/{version}"
        elif location.startswith("git+https://github.com/"):
            location = location[4:].split("?", 1)[0].split("#", 1)[0] + "/tree/" + location.split("#", 1)[1]
        else:
            raise ValueError(f"{name} {version}: check source manually")
        if not package["license"]:
            raise ValueError(f"{name} {version}: check license file manually")
        yield (name, version, package["license"], location)


if __name__ == "__main__":
    rows = sorted(inventory(json.load(sys.stdin)))
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(("crate", "version", "cargo_license", "source"))
    writer.writerows(rows)
