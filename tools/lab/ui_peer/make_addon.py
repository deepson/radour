#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Package a reviewed UI next to a portable Studio, never inside its LV2 tree."""
import argparse
from pathlib import Path
import shutil
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import overlay
import eq10q_start as launch


def prepare(kit, ui, archive, lgpl, out):
    base = overlay.base
    kit, ui = kit.resolve(strict=True), ui.resolve(strict=True)
    for parent in (kit, ui):
        base.require(not out.resolve().is_relative_to(parent), "Use a separate directory")
    overlay.verify(kit, ui)
    launch.validate(kit, ui)
    base.require(base.sha(archive) == base.SOURCE, "Wrong EQ10Q source")
    base.require("GNU LESSER GENERAL PUBLIC LICENSE" in lgpl.read_text() and
                 "Version 2.1" in lgpl.read_text(), "Expected LGPL-2.1")
    out.mkdir()
    shutil.copytree(ui, out / "overlay")
    start = out / "start-eq10q"
    shutil.copyfile(HERE / "eq10q_start.py", start)
    start.chmod(0o755)
    shutil.copyfile(HERE / "README-addon.md", out / "README.md")
    shutil.copyfile(lgpl, out / "LGPL-2.1.txt")
    src = out / "source"
    code = src / "tools/lab/ui_peer"
    code.mkdir(parents=True)
    for name in ("external.cc", "live.h", "worker.cc", "manifest.ttl", "test_peer.py",
                 "overlay.py", "make_addon.py", "eq10q_start.py", "README-addon.md"):
        shutil.copyfile(HERE / name, code / name)
    (src / "gtk2_ardour").mkdir()
    shutil.copyfile(HERE.parents[2] / "gtk2_ardour/lv2_external_ui.h", src / "gtk2_ardour/lv2_external_ui.h")
    shutil.copyfile(archive, src / "eq10q-ui-source.tar.gz")
    launch.validate(kit, out.resolve() / "overlay")
    sums = "".join(f"{base.sha(p)}  {p.relative_to(out)}\n" for p in sorted(out.rglob("*")) if p.is_file())
    (out / "SHA256SUMS").write_text(sums)
    print(f"{base.sha(out / 'SHA256SUMS')}  {out}/SHA256SUMS")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("kit", type=Path)
    p.add_argument("overlay", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--source", type=Path, required=True)
    p.add_argument("--lgpl", type=Path, default=Path("/usr/share/licenses/spdx/LGPL-2.1-or-later.txt"))
    args = p.parse_args()
    prepare(args.kit, args.overlay, args.source, args.lgpl, args.output)
