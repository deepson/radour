# SPDX-License-Identifier: GPL-3.0-or-later
"""Private copies only. Never invoke a Steam launcher, installer or user prefix."""
import json
import os
from pathlib import Path
import shutil
import subprocess as sp


def exercise(default, directory, helper):
    from faults import duplicate, fixture, open_peer, render

    assert Path(__file__) == Path("/winhost/test_runtime_profiles.py") and Path.cwd() == Path("/test")
    assert os.environ["HOME"] == "/test/home" and not Path("/dev/snd").exists()
    assert default.is_relative_to(Path("/test")) and helper == Path("/kit/GPUI/host/dawlab-windows")
    wine, proton = Path("/test/Wine/bin/wine"), Path("/test/Proton/proton")
    proton.write_text("#!/bin/sh\n# STEAM_COMPAT_DATA_PATH\ntouch /test/proton-ran\nexit 1\n")
    proton.chmod(0o700)
    a, b = Path("/test/standalone"), Path("/test/compatdata/42/pfx")
    for pfx in (a, b):
        shutil.copytree(default, pfx, symlinks=True)
    version = b.parent/"version"
    version.write_text("test-1\n")

    def invoke(prefix, *args, error=False):
        result = sp.run([helper, "--prefix", prefix, "--details", *args], stdout=sp.PIPE, timeout=100)
        info = json.loads(result.stdout)
        assert info["ok"] != error and (result.returncode != 0) == error, info
        assert not Path("/test/proton-ran").exists()
        return info

    def listed():
        p = open_peer(duplicate(Path("/examples/Studio/Studio.ardour")), True)
        effects = p.call("music.snapshot")["effects"]
        p.close()
        return sorted((e["uri"], e["key"]) for e in effects if e.get("format", "").startswith("Windows "))

    invoke(default, "--wine", wine, error=True)
    invoke(a, "--wine", "relative", error=True)
    invoke(a, "--proton", "", error=True)
    invoke(a, "--wine", "/usr/bin/true", error=True)
    invoke(a, "--proton", proton, error=True)
    invoke(b, "--wine", wine, error=True)
    found = invoke(a, "--wine", wine)
    assert not found["activated"] and found["runtime"]["kind"] == "wine" and found["candidates"] == 2
    assert not list(directory.glob("gpui-*.json")) and not (directory/"scan").exists()
    invoke(a, "--wine", wine, "--sync", error=True)
    accepted = invoke(a, "--wine", wine, "--sync", "--review", found["review"])
    assert accepted["count"] == 2 and accepted["runtime"] == found["runtime"], accepted
    assert invoke(a)["needs_runtime"]
    invoke(a, "--sync", error=True)
    keys = listed()
    assert len(keys) == 2, keys
    ref = render(fixture())
    print("PASS local Wine, explicit review, stable keys, PCM", len(ref), flush=True)

    pointer, = directory.glob("gpui-*.json")
    before = pointer.read_bytes()
    candidate = invoke(b, "--proton", proton)
    assert candidate["runtime"]["kind"] == "proton" and not candidate["activated"]
    version.write_text("test-2\n")
    invoke(b, "--proton", proton, "--sync", "--review", candidate["review"], error=True)
    assert before == pointer.read_bytes() and listed() == keys
    version.write_text("test-1\n")
    accepted = invoke(b, "--proton", proton, "--sync", "--review", candidate["review"])
    assert accepted["count"] == 2 and listed() == keys, accepted
    active = json.loads(pointer.read_bytes())
    assert active["prefix"] == str(b) and set(active["runtimes"]) == {str(a), str(b)}
    assert render(fixture()) == ref
    print("PASS mock Proton layout, direct Wine, no launcher, two classes and exact PCM", flush=True)

    version.write_text("test-2\n")
    assert not listed(), "changed compatdata was trusted"
    version.write_text("test-1\n")
    assert listed() == keys
    proton.write_text(proton.read_text()+"# changed\n")
    assert not listed(), "changed Proton script was trusted"
    assert not Path("/test/proton-ran").exists()
    print("PASS changed version and launcher rejected, both private profiles retained", flush=True)
