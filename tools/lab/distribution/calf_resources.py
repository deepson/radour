#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a separate Calf 0.90.9 LV2 candidate. No install or in-place edits."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve()
PATCH = HERE.with_suffix(".patch")
ARCHIVE = "2d304eed88e87438b2b8857a2f4480046bf4003bce2e17a042abdbbf7d59122f"
ORIGINAL = "af3eb26e3f4eb4d9f99136d7116ace4df3174a76ced3f2e269568f09965539d7"
BUNDLE = "lib/ardour9/LV2/calf.lv2"
STAGE = "LV2/calf.lv2"
BANKS = ("Hum", "Motor", "Static", "Noise", "Rumble", "Crackle", "Crinkle")
TOKEN = "urn:dawlab:calf-sf2:"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def files(root):
    require(root.is_dir() and root.resolve() == root, f"Expected real directory: {root}")
    result = {}
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink() and (path.is_dir() or path.is_file()), f"Unexpected link or device: {path}")
        if path.is_file():
            result[str(path.relative_to(root))] = dict(sha256=sha(path), size=path.stat().st_size)
    return result


def inventory(kit):
    data = json.loads((kit / "share/dawlab/lv2.json").read_text())
    info = data["bundles"]["calf.lv2"]
    require(info["version"] == "0.90.9-2" and len(set(info["plugins"])) == 52, "Unexpected Calf package")
    prefix = "lib/lv2/calf.lv2/"
    expected = {k[len(prefix):]: v for k, v in data["files"].items() if k.startswith(prefix)}
    require(expected["calf.so"]["sha256"] == ORIGINAL, "Unexpected original Calf DSP")
    require(files(kit / BUNDLE) == expected, "Packaged Calf files do not match lv2.json")
    return expected, sorted(info["plugins"])


def compile_dsp(tmp, src):
    env = dict(HOME=str(tmp), TMPDIR=str(tmp), PATH="/usr/bin:/bin", LC_ALL="C")
    build = tmp / "build"
    flags = f"-O2 -DNDEBUG -ffile-prefix-map={tmp}=."
    options = [
        "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", "-DCMAKE_INSTALL_PREFIX=/usr",
        f"-DLV2DIR={tmp}/lv2", "-DDAWLAB_DSP_ONLY=ON", "-DWANT_LV2=ON", "-DWANT_EXPERIMENTAL=ON",
        "-DWANT_GUI=OFF", "-DWANT_LV2_GUI=OFF", "-DWANT_JACK=OFF", "-DWANT_LASH=OFF",
        "-DWANT_SORDI=OFF", "-DCMAKE_SKIP_RPATH=ON", f"-DCMAKE_CXX_FLAGS_RELEASE={flags}",
        f"-DCMAKE_C_FLAGS_RELEASE={flags}", "-DCMAKE_SHARED_LINKER_FLAGS=-Wl,-z,defs,-z,relro,-z,now",
    ]
    for cmd in (["patch", "--batch", "--forward", "--fuzz=0", "-p1", "-i", PATCH],
                ["cmake", "-S", src, "-B", build, *options],
                ["cmake", "--build", build, "--parallel", "1", "--target", "calf"]):
        sp.run(cmd, check=True, env=env, cwd=src, stdout=sys.stderr)
    binary = build / "src/libcalf.so"
    blob = binary.read_bytes()
    require(blob.startswith(b"\x7fELF") and b"lv2_descriptor\0" in blob, "Missing LV2 entry point")
    for path in (b"/usr/share/calf", b"/home/", str(tmp).encode()):
        require(path not in blob, "Build contains a fixed resource or build path")
    return binary


def build(kit, archive, out):
    kit = kit.resolve(strict=True)
    require(not out.exists() and not out.is_symlink() and not out.resolve().is_relative_to(kit),
            "Use a new output directory outside the package")
    require(archive.is_file() and sha(archive) == ARCHIVE, "Expected pinned calf-0.90.9 source tarball")
    original, uris = inventory(kit)
    with tempfile.TemporaryDirectory(prefix="calf-build-", dir="/tmp") as work:
        tmp = Path(work)
        stage = tmp / "candidate"
        sources = stage / "source"
        sources.mkdir(parents=True)
        pinned = sources / "calf-0.90.9.tar.gz"
        shutil.copyfile(archive, pinned)
        require(sha(pinned) == ARCHIVE, "Archive changed during copy")
        with tarfile.open(pinned, "r:gz") as tf:
            tf.extractall(tmp, filter="data")
        src = tmp / "calf-0.90.9"
        for name in BANKS:
            bank = f"sf2/{name}.sf2"
            require(sha(src / bank) == original["resources/" + bank]["sha256"], f"Different bank: {name}")
        binary = compile_dsp(tmp, src)
        dest = stage / STAGE
        shutil.copytree(kit / BUNDLE, dest, ignore=shutil.ignore_patterns("calf.so"))
        shutil.copyfile(binary, dest / "calf.so")
        updated = files(dest)
        require(updated["calf.so"]["sha256"] != ORIGINAL, "Original DSP still present")
        require((updated | {"calf.so": original["calf.so"]}) == original, "Other bundle files changed")
        for path in (HERE, PATCH, src / "AUTHORS", src / "COPYING", src / "COPYING.GPL", src / "COPYING.ASSETS"):
            shutil.copyfile(path, sources / path.name)
        report = dict(schema=1, original_sha256=ORIGINAL, bundle=STAGE, plugins=uris,
                      files=updated, source=files(sources), soundfont_prefix=TOKEN,
                      asset_credit="Calf Studio Gear", compiled_soundfonts=[], testing_required=True)
        (stage / "calf-resources.json").write_text(json.dumps(report, sort_keys=True, indent=2) + "\n")
        shutil.copytree(stage, out)
        return updated["calf.so"]["sha256"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    digest = build(args.package, args.archive, args.output)
    print(f"{STAGE}/calf.so  sha256={digest}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, sp.SubprocessError, tarfile.TarError) as error:
        print(f"Ошибка сборки Calf: {error}", file=sys.stderr)
        sys.exit(2)
