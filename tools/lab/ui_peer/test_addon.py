#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a shipped EQ10Q launcher's preflight without opening Studio."""
import argparse
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eq10q_start as m


def test(kit, addon, tmp):
    env = {"HOME": str(tmp), "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}
    sp.run(["sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"], cwd=addon,
           env=env, timeout=10, check=True)
    opt = tmp / "Плагины EQ"
    shutil.copytree(addon, opt)
    launcher = opt / "start-eq10q"
    overlay = opt / "overlay"
    ui = overlay / "lv2" / m.BUNDLE

    def check(root=kit, previous=None, failure=None):
        cmd = [launcher, "--check"]
        if root:
            cmd.extend(["--studio", root])
        extra = {} if previous is None else {"LV2_PATH": previous}
        p = sp.run(cmd, env={**env, **extra}, capture_output=True, timeout=15, text=True)
        if failure is not None:
            m.require(p.returncode == 2 and failure in p.stderr and "start.sh" in p.stderr,
                      f"Expected refusal for {failure}: {p.stderr}")
            return
        m.require(p.returncode == 0 and not p.stderr, p.stderr)
        line = p.stdout.splitlines()[-1]
        expect = f"LV2_PATH={ui.parent}"
        if previous is None:
            m.require(line.startswith(expect + ":~/.lv2:/"), line)
        else:
            m.require(line == expect + (":" + previous if previous else ""), line)

    check()
    check(previous="/work/user one:/opt/local/lv2:/work/user one")
    check(previous="")
    check(root=None, failure="--studio")
    print("PASS relocated package, default, custom and explicitly empty LV2_PATH")
    box = tmp / "DAW-Lab-Linux-51"
    box.mkdir()
    shutil.copy2(kit / "start.sh", box / "start.sh")
    m.require(m.studio(tmp) == box, "single adjacent kit not selected")
    (tmp / "DAW-Lab-Linux-52").mkdir()
    check(root=None, failure="--studio")
    check()
    print("PASS ambiguous adjacent kits refused, --studio accepted")

    # Only the small metadata and DSP subset is needed to exercise rejections.
    index = Path("share/dawlab/lv2.json")
    bank = Path("lib/ardour9/LV2") / m.BANK
    (box / index).parent.mkdir(parents=True)
    shutil.copyfile(kit / index, box / index)
    (box / bank).mkdir(parents=True)
    for name in ("eq10qs.so", "eq10qs.ttl", "manifest.ttl"):
        shutil.copyfile(kit / bank / name, box / bank / name)
    for name in ("eq10qs.so", "eq10qs.ttl", "manifest.ttl"):
        (box / bank / name).write_bytes(b"edited")
        check(box, failure=name)
        shutil.copyfile(kit / bank / name, box / bank / name)
    (box / bank / "gui").mkdir()
    check(box, failure="свой редактор")
    print("PASS changed DSP, port layout, manifest and competing UI refused")
    bad = overlay / "lv2/extra.lv2"
    bad.mkdir()
    check(failure="Посторонний")
    bad.rmdir()
    bad.symlink_to(ui)
    check(failure="Посторонний")
    bad.unlink()
    peer = ui / "eq10q-peer"
    peer.chmod(0o600)
    check(failure="eq10q-peer")
    peer.chmod(0o700)
    (ui / "eq10q-external.so").write_bytes(b"edited")
    check(failure="eq10q-external.so")
    (overlay / "overlay.json").write_text("{}")
    check(failure="overlay.json")
    print("PASS unexpected bundle, symlink, non-executable peer, proxy and index corruption refused")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("kit", type=Path)
    p.add_argument("addon", type=Path)
    args = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="eq-preflight-", dir="/tmp") as work:
        test(args.kit.resolve(strict=True), args.addon.resolve(strict=True), Path(work))
