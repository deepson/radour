# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage two reviewed bridge versions and the same Wine for disposable Studio probes."""
import hashlib
import importlib.util
import json
from pathlib import Path
import stat

spec = importlib.util.spec_from_file_location("studio_runner", Path(__file__).with_name("runner.py"))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
require = runner.require
# The digest commits to every relative path, mode, size and file hash.
# The graphics payload may differ. These probes never stage DXVK/VKD3D.
WINE = "8f5530c34286a8bac19910e49f31b2ec8617775d6117a0c90c00858ff0c175de"
RELEASE = "63f0852fe59df16a61d31030a60e581e3a25ab653f1c1d15c6d9398b6c0b871e"
# All nine files from upstream build 7529c2d67330f7507649e903ce90782b58153a95.
DEVELOPMENT = "ef3bc35915b6380e293613986a85fbe7a23d89adff48b9402c1b356e8b876d95"
INVENTORIES = {
    "9bf4244c3984621a8a4f5c7221b40be13808ee2c63f2542e0f3c18826427cec8": DEVELOPMENT,
    "7b85b48f2b2287658f14b398c4c7db78149653784d9fab4a4401564417d07ae0": RELEASE,
    "7ab9dc8eca0d7cb5cb3cbfacec2b2a8918876ae35d0a00a05950341cfb732f8a": RELEASE,
}


def verified(studio):
    manifest = studio / "share/dawlab/runtime.json"
    runner.regular(manifest)
    raw = manifest.read_bytes()
    bridge = INVENTORIES.get(hashlib.sha256(raw).hexdigest())
    require(bridge in (RELEASE, DEVELOPMENT), "unreviewed runtime.json")
    files = json.loads(raw)["files"]
    selected = {}
    for part, count, checksum in (("wine", 1799, WINE), ("yabridge", 9, bridge)):
        folder = {k: v for k, v in files.items() if k.startswith(f"runtime/{part}/")}
        data = json.dumps(folder, sort_keys=True, separators=(",", ":")).encode()
        require(len(folder) == count and hashlib.sha256(data).hexdigest() == checksum,
                f"unreviewed {part} inventory")
        selected.update(folder)
    return selected, bridge


def packages(studio):
    if verified(studio)[1] == DEVELOPMENT:
        return (runner.PACKAGES[0], "yabridge-7529c2d6", "yabridgectl-7529c2d6")
    return runner.PACKAGES


def runtime(studio, temp):
    selected, bridge = verified(studio)
    index = runner.mtree()
    root = studio / "runtime"
    require(stat.S_ISDIR(root.lstat().st_mode), "linked runtime root")
    seen = set()
    for part in ("wine", "yabridge"):
        folder = root / part
        require(stat.S_ISDIR(folder.lstat().st_mode), "linked runtime component")
        for src in folder.rglob("*"):
            if stat.S_ISDIR(src.lstat().st_mode):
                continue
            st = runner.regular(src)
            key = src.relative_to(studio).as_posix()
            require(key in selected and st.st_nlink == 1, "unexpected file or hardlink")
            meta = selected[key]
            require(meta["size"] == st.st_size and meta["mode"] == stat.S_IMODE(st.st_mode),
                    f"size or mode mismatch for {key}")
            if part == "wine" or bridge == RELEASE:
                require(runner.source_sha(index, key) == meta["sha256"], f"mtree mismatch for {key}")
            runner.stage(src, temp / key, meta["sha256"], meta["mode"])
            seen.add(key)
    require(selected.keys() == seen, "incomplete runtime")
    return len(seen)
