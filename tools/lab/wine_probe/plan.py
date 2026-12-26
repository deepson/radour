#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Write a paired, dry-only bubblewrap plan. No shell, Wine, wrapper or host is invoked."""
import argparse
import hashlib
import json
from pathlib import Path
import stat
import sys

ARCHIVES = ("wine", "yabridge")
REQUIRED = {"runtime/wine/bin/wine", "runtime/wine/bin/wineserver",
            "runtime/yabridge/yabridge-host.exe", "runtime/yabridge/yabridge-host.exe.so",
            "runtime/yabridge/libyabridge-vst2.so", "runtime/yabridge/libyabridge-chainloader-vst2.so"}
ENV = {"HOME": "/profile", "XDG_DATA_HOME": "/profile/share", "XDG_RUNTIME_DIR": "/profile/run",
       "XDG_CACHE_HOME": "/profile/cache", "XDG_CONFIG_HOME": "/profile/config",
       "WINEPREFIX": "/profile/wine", "WINELOADER": "/runtime/wine/bin/wine",
       "WINESERVER": "/runtime/wine/bin/wineserver", "WINEDLLOVERRIDES": "mscoree,mshtml=",
       "LAB_PROBE": "sandbox", "LC_ALL": "C", "OPENSSL_CONF": "/dev/null",
       "PATH": "/runtime/yabridge:/runtime/wine/bin:/usr/bin:/bin"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def regular(root, name):
    path = root
    for part in name.split("/"):
        require(part and part not in (".", ".."), "invalid component name")
        path = path / part
        require(not path.is_symlink(), "linked component")
    require(stat.S_ISREG(path.stat().st_mode), "non-file in input")
    return path


def verify_runtime(root):
    manifest = regular(root, "share/dawlab/runtime.json")
    key = digest(manifest)
    require(regular(root, "share/dawlab/runtime.json.sha256").read_text() == key + "  runtime.json\n",
            "runtime metadata changed")
    report = json.loads(manifest.read_bytes())
    require(report["schema"] == 1 and report["platform"] == "linux-x86_64", "wrong runtime")
    seen = set()
    for module in ARCHIVES:
        folder = root / "runtime" / module
        require(not (root / "runtime").is_symlink() and not folder.is_symlink() and folder.is_dir(), "missing runtime")
        for file in folder.rglob("*"):
            require(not file.is_symlink(), "linked runtime path")
            if file.is_dir():
                continue
            relative = file.relative_to(root).as_posix()
            statbuf = file.stat()
            require(stat.S_ISREG(statbuf.st_mode) and statbuf.st_nlink == 1, "unsupported runtime file")
            require(report["files"][relative] == {"mode": stat.S_IMODE(statbuf.st_mode),
                    "size": statbuf.st_size, "sha256": digest(file)}, "runtime component changed")
            seen.add(relative)
    expected = {path for path in report["files"] if path.startswith(("runtime/wine/", "runtime/yabridge/"))}
    require(REQUIRED <= seen == expected, "incomplete Wine or yabridge")
    return {"manifest_sha256": key, "versions": {
        name: report["components"][name]["version"] for name in ARCHIVES}}


def plan(probe, studio, out, case):
    probe, studio = probe.resolve(strict=True), studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio) and not out.resolve().is_relative_to(probe),
            "keep the plan outside input trees")
    metadata = verify_runtime(studio)
    index = json.loads(regular(probe, "index.json").read_bytes())
    require(index["schema"] == 1 and index["wine_executed"] is False, "wrong fixture")
    for item in ("probe-yabridge", "Gain64.dll"):
        require(digest(regular(probe, item)) == index["sha256"][item], "fixture changed")
    require(0 <= case < len(index["runs"]), "no matching native run")
    baseline = index["runs"][case]
    rate, block, count, cycles = baseline["case"]
    require(all(type(x) is int for x in baseline["case"]) and 2 <= count <= 16 and
            8000 <= rate <= 192000 and 8 <= block <= 8192 and 1 <= cycles <= 1000000, "invalid paired case")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    runs = {}
    for mode, group in (("isolated", ""), ("shared", "lab-gain-probe")):
        config = out / (mode + ".toml")
        config.write_text('["Gain.so"]\n' + (f'group = "{group}"\n' if group else ""), encoding="utf-8")
        args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
                "--cap-drop", "ALL", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
                "--tmpfs", "/run", "--tmpfs", "/profile", "--dir", "/profile/share",
                "--perms", "0700", "--dir", "/profile/run"]
        for system in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
            if Path(system).exists():
                args.extend(["--ro-bind", system, system])
        for name in ARCHIVES:
            args.extend(["--ro-bind", str(studio / "runtime" / name), "/runtime/" + name])
        args += ["--symlink", "/runtime/yabridge", "/profile/share/yabridge",
                 "--ro-bind", str(probe / "probe-yabridge"), "/probe/host",
                 "--ro-bind", str(probe / "Gain64.dll"), "/probe/fixture/Gain.dll",
                 "--ro-bind", str(studio / "runtime/yabridge/libyabridge-chainloader-vst2.so"),
                 "/probe/wrappers/Gain.so",
                 "--symlink", "../fixture/Gain.dll", "/probe/wrappers/Gain.dll",
                 "--ro-bind", str(config), "/probe/wrappers/yabridge.toml", "--chdir", "/probe"]
        for key, value in ENV.items():
            args.extend(["--setenv", key, value])
        args += ["--", "/probe/host", *map(str, baseline["case"])]
        runs[mode] = {"configuration_sha256": digest(config), "argv": args}
    result = {"schema": 1, "dry_run": True, "execution_verified": False, "case": baseline["case"],
              "reference_pcm_sha256": baseline["pcm_sha256"], "fixture_sha256": index["sha256"],
              "runtime": metadata, "plans": runs}
    (out / "plan.json").write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--probe", required=True, type=Path)
    parser.add_argument("--studio", required=True, type=Path, help="directory with runtime/ and share/dawlab/")
    parser.add_argument("--out", required=True, type=Path, help="new private plan directory")
    parser.add_argument("--case", type=int, default=0, help="native case index, at least two instances")
    args = parser.parse_args()
    try:
        info = plan(**vars(args))
        print(json.dumps({"runtime": info["runtime"], "case": info["case"], "execution_verified": False}))
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"wine_probe plan: {error}")
