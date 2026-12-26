#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a local VST3 index with the fork's out-of-process scanner.

Only explicit system modules are eligible. Neither the engine nor a .ardour
file can nominate a path. Run again after upgrading the module. A missing or
changed module never launches the scanner as a side effect of opening a DAW.
"""
import argparse
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[3]
BANK = {
    "rnnoise": ("ABCDEF019182FAEB5765726D526E6E31", "werman"),
    "lsp-plugins": ("647370206B316D202020202062677379", "LSP VST3"),
}

def scan(tree, host, name):
    uid, vendor = BANK[name]
    bundle=Path("/usr/lib/vst3")/(name+".vst3")
    binary=bundle/"Contents/x86_64-linux"/(name+".so")
    if not binary.is_file() or binary.resolve()!=binary:
        raise ValueError(f"{name}: system VST3 not found")
    scanner=tree/"build/libs/fst/ardour-vst3-scanner"
    target=host/"vst3"
    target.mkdir(mode=0o700,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="v3-", dir=target) as folder:
        cache=Path(folder)/"cache"
        env=dict(HOME=folder,XDG_CONFIG_HOME=folder,XDG_CACHE_HOME=str(cache),
                 PATH="/usr/bin:/bin",LC_ALL="C",LD_LIBRARY_PATH=str(host/"lib"))
        proc=subprocess.Popen([scanner,"-q","-f",bundle],cwd=folder,env=env,
                              stdin=subprocess.DEVNULL,start_new_session=True)
        try:
            rc=proc.wait(timeout=12)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid,signal.SIGKILL)
            proc.wait()
            raise ValueError(f"{name}: scanner timed out") from None
        if rc:
            raise ValueError(f"{name}: scanner exited with status {rc}")
        files=list(cache.glob("*/vst/*.v3i"))
        if len(files)!=1 or files[0].is_symlink() or files[0].stat().st_size>1048576:
            raise ValueError(f"{name}: missing or oversized VST3 cache")
        src=files[0]
        root=ET.parse(src).getroot()
        if root.tag!="VST3Cache" or root.get("bundle")!=str(bundle) or root.get("module")!=str(binary):
            raise ValueError(f"{name}: unexpected module in scanner result")
        supported=[c for c in root.findall("VST3Info") if c.get("uid")==uid and c.get("vendor")==vendor]
        if (len(supported)!=1 or supported[0].get("n_inputs")!="1" or
                supported[0].get("n_outputs")!="1"):
            raise ValueError(f"{name}: incompatible reference class")
        uids=[c.get("uid") for c in root.findall("VST3Info")]
        if not uids or None in uids or len(uids)!=len(set(uids)) or len(uids)>1024:
            raise ValueError(f"{name}: unknown VST3 class")
        dest=target/(name+".v3i")
        os.replace(src,dest)
        print(f"{name} ({len(uids)} indexed classes, reference {uid}) → {dest}")

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host",type=Path)
    parser.add_argument("--tree",type=Path,default=ROOT)
    parser.add_argument("--module",choices=BANK,default="rnnoise")
    args=parser.parse_args()
    try:
        scan(args.tree.resolve(),args.host.resolve(),args.module)
    except (ValueError,OSError,ET.ParseError) as e:
        parser.error(str(e))
