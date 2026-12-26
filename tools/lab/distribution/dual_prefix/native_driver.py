# SPDX-License-Identifier: GPL-3.0-or-later
"""Private payload of native_pair.py. All mutable paths are in the namespace."""
from contextlib import ExitStack
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
from types import SimpleNamespace


LIB = Path("/studio/lib/ardour9")
ROOT = Path("/profile")
SESSION = ROOT / "test/Dual/Dual.ardour"
PREFIX = [ROOT / "pfx-A", ROOT / "pfx-B"]
NAMES = ["Gain", "Alternate"]
IDS = [0x4c477031, 0x4c477032]
FOLDERS = [ROOT / side / ".vst/yabridge" for side in ("left", "right")]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def paths(index, name):
    return (FOLDERS[index] / (name + ".so"),
            PREFIX[index] / "drive_c/Program Files/VstPlugins" / (name + ".dll"))


def install(index, name, stem, *, rename_from=None):
    wrapper, dll = paths(index, name)
    for path in (wrapper, dll):
        path.parent.mkdir(parents=True, exist_ok=True)
        if path == dll and rename_from is not None:
            rename_from.rename(dll)
        else:
            shutil.copyfile("/probe/" + stem + path.suffix, path)
    peer = wrapper.with_suffix(".dll")
    if not peer.is_symlink():
        peer.symlink_to(dll)
    env = dict(os.environ, LD_LIBRARY_PATH=str(LIB), ARDOUR_DLL_PATH=str(LIB),
               ARDOUR_DATA_PATH="/studio/share/ardour9", ARDOUR_CONFIG_PATH="/studio/etc/ardour9")
    scan = subprocess.run([LIB / "ardour-vst-scanner", "-v", wrapper], env=env, text=True,
                          stderr=subprocess.STDOUT, stdout=subprocess.PIPE, timeout=10)
    require(scan.returncode == 0, scan.stdout)


def preview(select, names):
    # Substitute only profile preparation. Actual pair selection reads the
    # scanner's two stamped caches, resolves peers and compares all unique IDs.
    def prepare(query, *unused):
        index = PREFIX.index(query.prefix)
        wrapper, dll = paths(index, names[index])
        revision = hashlib.sha256(bytes(dll) + dll.read_bytes() + wrapper.read_bytes()).hexdigest()
        env = dict(WINEPREFIX=str(query.prefix), WINELOADER="/absent/wine", WINESERVER="/absent/wineserver",
                   DAWLAB_WINDOWS_VST2=str(wrapper.parent))
        return env, dict(wine=env["WINELOADER"], scan={"vst2": str(wrapper.parent)}, plugins=1, sha256=revision)

    module = SimpleNamespace(ORIGINAL="DAWLAB_WINDOWS_DATA_HOME", executable=Path, absolute=Path,
                             plain=Path, prepare=prepare)
    with ExitStack() as stack:
        summary, env, _ = select(SimpleNamespace(wine=None, prefix=PREFIX), os.environ, Path("/studio"), module, stack)
    require("WINEPREFIX" not in env, "unexpected global prefix")
    return dict(summary, ok=True, dry_run=True), env


def approval(report, names):
    return dict(sha256=report["sha256"], routes={
        route: dict(id=IDS[i], prefix=str(PREFIX[i]), dll=str(paths(i, names[i])[1]))
        for i, route in enumerate(NAMES)})


def session(phase, names, report, env, approved, check):
    ids = check(report, approved, SESSION.read_bytes() if phase == "reopen" else None)
    require(ids == dict(zip(NAMES, IDS)), "wrong approval")
    # Only the two checked scan paths reach the native control.
    launch = dict(os.environ)
    for key in ("DAWLAB_WINDOWS_VST2", "DAWLAB_WINDOWS_VST2_SECOND"):
        launch[key] = env[key]
    wrappers = [paths(i, name)[0] for i, name in enumerate(names)]
    result = subprocess.run(["/studio/bin/ardour9-lua", "--", "/probe/native.lua", phase, *wrappers],
                            env=launch, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=15)
    rows = re.findall(r"^PAIR_INSERT\|(\w+)\|(\d+)\|(\d+)\|([.\d]+)$", result.stdout, re.M)
    require(result.returncode == 0 and result.stdout.splitlines().count("PAIR_OK|" + phase) == 1
            and len(rows) == 2 and rows[0][1] != rows[1][1], result.stdout[-3000:])
    check(report, approved, SESSION.read_bytes())
    print(phase, names, rows)
    return rows


def blocked(action, reason):
    try:
        action()
    except ValueError as exc:
        require(reason in str(exc), str(exc))
        print("BLOCK", reason)
        return
    raise AssertionError("Expected refusal: " + reason)


def run():
    require(os.getenv("LAB_IDENTITY") == "sandbox" and Path.cwd() == Path("/probe")
            and os.getenv("HOME") == "/profile" and not any(k.startswith("WINE") for k in os.environ),
            "run only via native_pair.py")
    check = runpy.run_path("/probe/identity.py")["check"]
    select = runpy.run_path(str(LIB / "dawlab-pair-windows"))["select"]
    (ROOT / "test").mkdir()
    names = ["Keys", "Keys"]
    for i, prefix in enumerate(PREFIX):
        (prefix / "dosdevices").mkdir(parents=True)
        install(i, names[i], "AB"[i])
    report, env = preview(select, names)
    original = approval(report, names)
    rows = session("create", names, report, env, original, check)
    report, env = preview(select, names)
    require(rows == session("reopen", names, report, env, original, check), "changed insert")

    # New scan root and DLL path, preserving the ID and the saved session.
    old_dll = paths(1, names[1])[1]
    names[1] = "Renamed"
    FOLDERS[1] = ROOT / "revision2/.vst/yabridge"
    install(1, names[1], "B", rename_from=old_dll)
    require(not old_dll.exists(), "stale peer after rename")
    report, env = preview(select, names)
    blocked(lambda: check(report, original, SESSION.read_bytes()), "полный путь DLL")
    renewed = approval(report, names)
    require(rows == session("reopen", names, report, env, renewed, check), "changed insert after rename")

    # Replacement between the last scan and opening the session must fail
    # before the approval check. No DAW calls below this point.
    shutil.copyfile("/probe/A.dll", paths(1, names[1])[1])
    blocked(lambda: preview(select, names), "свежий кэш")
    # Even a new filename and fresh native scan cannot disambiguate a copied ID.
    install(1, names[1], "A")
    blocked(lambda: preview(select, names), "Повторный VST2 ID")
    print("PASS native paired VST2 identity, Dummy 48 kHz")


if __name__ == "__main__":
    run()
