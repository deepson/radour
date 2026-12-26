#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a pinned Gain fixture, verify a Studio runtime, optionally run a private AB pair."""
import argparse
from collections import Counter
import gzip
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import posixpath
import re
import shutil
import stat
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
SOURCES = {
    "gain.c": "c27e24ec19e703ae9625deda48702e0617b576ee36dd8522c51660a59feb9512",
    "host.cc": "d45c7d54a5f4f0ec7b545556c672808b0239ab1167ca225124362ed71b304328",
    "build.py": "160405f93fb9be28095b555ef968bf8ad3a0f3a35ba67bd332c353532dfed3da",
    "observer.py": "53041ad4df7c10026342a66a088398ae5008be8cff1646449728549c68320f1f",
}
HEADER = "libs/ardour/ardour/vestige/vestige.h"
HEADER_SHA = "67c81979354b9d6bae5ff19beb288654faa3577b8586df9d669129b8c727d26c"
GAIN_SHA = "5fece8de32d45b6e9d0c58f19abb56220c0b3e3a407dee00f9b0d6973f9e5789"
XVFB_SHA = "7a554e64e6d2321d3454ada906b44863b749cacf2d9dce61a14b7d4385f714cb"
MANIFEST_SHA = "7b85b48f2b2287658f14b398c4c7db78149653784d9fab4a4401564417d07ae0"
PACKAGES = ("wine-staging-11.22-1", "yabridge-5.1.1-10", "yabridgectl-5.1.1-10")
MODES = {"A": "isolated", "B": "shared"}
HOSTING = {"isolated": "individually, 64-bit", "shared": 'plugin group "lab-gain-probe", 64-bit'}
TIMEOUT = 150


def require(ok, why):
    if not ok:
        raise ValueError(why)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def regular(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode), f"non-file input {path.name}")
    return info


def stage(src, dst, expected, mode=0o644):
    regular(src)
    dst.parent.mkdir(parents=True, exist_ok=True)
    with src.open("rb") as source, dst.open("xb") as target:
        shutil.copyfileobj(source, target, 1024 * 1024)
    require(sha(dst) == expected, f"unverified {src.name}")
    dst.chmod(mode)


def mtree():
    """Bind each digest to one package pathname, including materialized Wine aliases."""
    result = {}
    for package in PACKAGES:
        file = Path("/var/lib/pacman/local") / package / "mtree"
        regular(file)
        with gzip.open(file, "rt", encoding="utf-8") as stream:
            for line in stream:
                if not line.startswith("./usr/"):
                    continue
                key, *attributes = line.split()
                row = dict(field.split("=", 1) for field in attributes if "=" in field)
                if "sha256digest" in row or "link" in row:
                    result[package, key[6:]] = row
    return result


def source_sha(index, path):
    _, component, relative = path.split("/", 2)
    if component == "wine":
        package = PACKAGES[0]
    else:
        require(component == "yabridge" and "/" not in relative, "unexpected runtime module")
        package = PACKAGES[2 if relative == "yabridgectl" else 1]
        relative = ("lib/" if relative.startswith("lib") else "bin/") + relative
    row = index[package, relative]
    if "link" in row:
        target = posixpath.normpath(posixpath.join(posixpath.dirname(relative), row["link"]))
        row = index[package, target]
    return row["sha256digest"]


def runtime(studio, temp):
    manifest = studio / "share/dawlab/runtime.json"
    regular(manifest)
    payload = manifest.read_bytes()
    require(hashlib.sha256(payload).hexdigest() == MANIFEST_SHA, "unknown runtime inventory")
    info = json.loads(payload)
    index = mtree()
    selected = {k: v for k, v in info["files"].items() if k.startswith(("runtime/wine/", "runtime/yabridge/"))}
    require(len(selected) == 1808, "wrong runtime size")
    require(stat.S_ISDIR((studio / "runtime").lstat().st_mode), "linked runtime root")
    seen = set()
    for part in ("wine", "yabridge"):
        folder = studio / "runtime" / part
        require(stat.S_ISDIR(folder.lstat().st_mode), "linked component")
        for src in folder.rglob("*"):
            if stat.S_ISDIR(src.lstat().st_mode):
                continue
            st = regular(src)
            key = src.relative_to(studio).as_posix()
            require(key in selected and st.st_nlink == 1, "unexpected runtime path")
            meta = selected[key]
            require(meta["size"] == st.st_size and meta["mode"] == stat.S_IMODE(st.st_mode)
                    and source_sha(index, key) == meta["sha256"], f"mtree mismatch for {key}")
            stage(src, temp / key, meta["sha256"], meta["mode"])
            seen.add(key)
    require(selected.keys() == seen, "incomplete runtime")
    return len(seen)


WARMUP_BARRIER = r"""
    if (std::getenv("LAB_THREAD_SNAPSHOT")) {
        std::ofstream ready("/tmp/interval", std::ios::app);
        ready << "LAB_SNAPSHOT_READY\n" << std::flush;
        check(ready.good(), "write warmup marker");
        std::ifstream gate("/tmp/lab-warmup");
        std::string ack;
        check(std::getline(gate, ack) && ack == "ok", "warmup barrier");
    }
"""


def controls(temp, block):
    """Import only the verified build helper, from a private copy with a fixed include tree."""
    src = temp / "tree/tools/lab/wine_probe"
    for filename, digest in SOURCES.items():
        stage(HERE / filename, src / filename, digest)
    stage(HERE.parents[2] / HEADER, temp / "tree" / HEADER, HEADER_SHA)
    # Logical markers delimit PSS collection outside the timed interval.
    # Only the disposable bridge host gains these lines. Gain and the native host are unchanged.
    path = src / "host.cc"
    text = "#include <fstream>\n" + path.read_text()
    for line, label in (("    const Scheduling before;", "BEGIN"), ("    const Scheduling after;", "END")):
        require(text.count(line) == 1, "host marker mismatch")
        marker = ('    { std::ofstream out("/tmp/interval", std::ios::app); '
                  'out << "LAB_WINDOW_' + label + '\\n" << std::flush; '
                  'check(out.good(), "write interval marker"); }')
        if label == "BEGIN":
            marker = WARMUP_BARRIER + marker
        text = text.replace(line, "#ifdef LAB_PROBE_BRIDGE\n" + marker + "\n#endif\n" + line)
    path.write_text(text)
    spec = importlib.util.spec_from_file_location("pinned_probe", src / "build.py")
    build = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(build)
    idx = build.build(temp / "probe", [(48000, block, 4, 128)])
    require(idx["sha256"]["Gain64.dll"] == GAIN_SHA, "unexpected Gain64.dll")
    stage(src / "observer.py", temp / "observer.py", SOURCES["observer.py"])
    return build, idx


BOOT = r"""
ulimit -c 0
umask 077
mkdir -p /tmp/.X11-unix
/xvfb :3 -screen 0 1280x720x24 -nolisten tcp -noreset >&2 &
for n in {1..100}; do test ! -S /tmp/.X11-unix/X3 || break; sleep .025; done
test -S /tmp/.X11-unix/X3
/runtime/wine/bin/wine wineboot.exe -i >&2
/runtime/wine/bin/wineserver -w >&2
test -f /profile/wine/system.reg
exec /usr/bin/python3 -IB /probe/observer.py "$@"
"""


def workload(block, cycles=None, long_seconds=None):
    require(type(block) is int and block in (64, 128, 256), "invalid block size")
    if long_seconds is not None:
        require(cycles is None and type(long_seconds) is int and 300 <= long_seconds <= 600,
                "use --long-seconds 300..600 without --cycles")
        # Round up to a whole block, including odd seconds with a 256-frame block.
        return (48000 * long_seconds + block - 1) // block
    if cycles is None:
        return 128
    require(type(cycles) is int and 128 <= cycles <= 10000, "use --cycles 128..10000")
    return cycles


def sandbox(temp, mode, block, cycles, long_seconds=None, *, no_pss=False, thread_snapshot=False):
    """The runner never reads plan.json and accepts no plugin, program or shell arguments."""
    expected = workload(block, cycles if long_seconds is None else None, long_seconds)
    require(mode in HOSTING and type(cycles) is int and cycles == expected, "invalid workload")
    env = {"HOME": "/profile", "XDG_DATA_HOME": "/profile/share", "XDG_RUNTIME_DIR": "/profile/run",
           "XDG_CACHE_HOME": "/profile/cache", "XDG_CONFIG_HOME": "/profile/config",
           "WINEPREFIX": "/profile/wine", "WINELOADER": "/runtime/wine/bin/wine",
           "WINESERVER": "/runtime/wine/bin/wineserver", "WINEDEBUG": "-all",
           "WINEDLLOVERRIDES": "mscoree,mshtml,winemenubuilder.exe=",
           "DISPLAY": ":3", "LAB_PROBE": "sandbox", "LC_ALL": "C", "OPENSSL_CONF": "/dev/null",
           "PATH": "/runtime/yabridge:/runtime/wine/bin:/usr/bin:/bin"}
    require(type(no_pss) is bool and type(thread_snapshot) is bool, "unexpected observation options")
    if no_pss:
        env["LAB_NO_PSS"] = "1"
    if thread_snapshot:
        env["LAB_THREAD_SNAPSHOT"] = "1"
    cmd = ["/usr/bin/bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
           "--cap-drop", "ALL", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
           "--tmpfs", "/run", "--tmpfs", "/profile", "--dir", "/profile/share",
           "--perms", "0700", "--dir", "/profile/run"]
    for path in ("/usr", "/bin", "/lib", "/lib64", "/etc/fonts", "/etc/ld.so.cache",
                 "/etc/localtime", "/etc/X11/xkb"):
        if Path(path).exists():
            cmd += ["--ro-bind", path, path]
    for path, dest in (("passwd", "/etc/passwd"), ("group", "/etc/group"), ("Xvfb", "/xvfb"),
                       ("runtime/wine", "/runtime/wine"), ("runtime/yabridge", "/runtime/yabridge"),
                       ("probe/probe-yabridge", "/probe/host"), ("observer.py", "/probe/observer.py"),
                       ("probe/Gain64.dll", "/probe/fixture/Gain.dll"),
                       ("runtime/yabridge/libyabridge-chainloader-vst2.so", "/probe/wrappers/Gain.so"),
                       (mode + ".toml", "/probe/wrappers/yabridge.toml")):
        cmd += ["--ro-bind", str(temp / path), dest]
    cmd += ["--symlink", "/runtime/yabridge", "/profile/share/yabridge",
            "--symlink", "../fixture/Gain.dll", "/probe/wrappers/Gain.dll", "--chdir", "/probe"]
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    args = [str(block), str(cycles)]
    if long_seconds is not None:
        args.append(str(long_seconds))
    return cmd + ["--", "/bin/bash", "-euc", BOOT, "probe", *args]


def verify_mode(log, mode):
    expected = {"hosting mode": HOSTING[mode], "plugin": "/probe/fixture/Gain.dll",
                "library": "/runtime/yabridge/libyabridge-vst2.so", "plugin type": "VST2",
                "host": "/runtime/yabridge/yabridge-host.exe"}
    records = {}
    for ident, key, value in re.findall(r"^\d\d:\d\d:\d\d \[(Gain-[^\]]+)\] ([a-z ]+): +'([^'\n]*)'$", log, re.M):
        if key in expected or key == "realtime":
            entry = records.setdefault(ident, {})
            require(key not in entry, "repeated hosting record")
            entry[key] = value
    require(len(records) == 8, "expected four probes and four restored instances")
    for row in records.values():
        require(all(row.get(k) == v for k, v in expected.items()), "unexpected plugin or hosting mode")
    return {"confirmed_mode": mode, "instance_records": len(records),
            "reported_realtime": dict(Counter(row.get("realtime", "unknown") for row in records.values()))}


def observations(log, mode, *, no_pss=False, thread_snapshot=False):
    records = re.findall(r"^LAB_OBSERVER (.+)$", log, re.M)
    require(len(records) == 1 and log.count("LAB_WINDOW_BEGIN") == log.count("LAB_WINDOW_END") == 1,
            "missing measurement window")
    rows = json.loads(records[0])
    require(log.count("LAB_PSS_DISABLED") == int(no_pss) and (not no_pss or rows == []),
            "unexpected PSS collection")
    events = re.findall(r"^LAB_(?:WINDOW_BEGIN|WINDOW_END|SNAPSHOT_READY)$", log, re.M)
    expected_events = ["LAB_WINDOW_BEGIN", "LAB_WINDOW_END"]
    if thread_snapshot:
        expected_events.insert(0, "LAB_SNAPSHOT_READY")
    snapshots = re.findall(r"^LAB_SCHEDULER (.+)$", log, re.M)
    require(events == expected_events and len(snapshots) == int(thread_snapshot),
            "unexpected snapshot phase")
    extra = {}
    if thread_snapshot:
        snapshot = json.loads(snapshots[0])
        require(snapshot["phase"] == "after_warmup" and snapshot["loader"]["processes"] == 1,
                "missing loader snapshot")
        extra["thread_snapshot"] = snapshot
    counts = [row["hosts"] for row in rows]
    valid = [row["pss_kib"] for row in rows if row["hosts"] and row["pss_kib"] is not None]
    expected = 4 if mode == "isolated" else 1
    return {**extra, "samples": len(rows), "hosts_min": min(counts, default=None), "hosts_max": max(counts, default=None),
            "host_count_confirmed": bool(counts) and min(counts) == max(counts) == expected,
            "pss_samples": len(valid), "hosts_pss_peak_kib": max(valid, default=None),
            "inaccessible_max": max((row["inaccessible"] for row in rows), default=None)}


def sidecar(path, payload, compressed):
    require(len(payload) <= (16 if compressed else 4) * 1024**2, "oversized probe output")
    if compressed:
        path = path.with_suffix(path.suffix + ".gz")
        payload = gzip.compress(payload, compresslevel=5, mtime=0)
    require(len(payload) <= 4 * 1024**2, "oversized sidecar")
    with path.open("xb") as target:
        target.write(payload)


def run_one(temp, out, build, pair, order, mode, block, cycles, long_seconds=None, *,
            no_pss=False, thread_snapshot=False):
    prefix = out / f"{pair:02d}-{order}-{mode}"
    cmd = sandbox(temp, mode, block, cycles, long_seconds, no_pss=no_pss, thread_snapshot=thread_snapshot)
    compressed = long_seconds is not None
    with tempfile.TemporaryFile(dir=temp) as log:
        try:
            proc = subprocess.run(cmd, cwd=temp, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=log,
                                  timeout=TIMEOUT + (long_seconds or 0), check=True)
        finally:
            log.seek(0)
            payload = log.read(16 * 1024**2 + 1)
            sidecar(prefix.with_suffix(".log"), payload, compressed)
    require(len(proc.stdout) <= 16 * 1024**2, "oversized host report")
    report = json.loads(proc.stdout)
    require(report["backend"] == "yabridge" and report["schema"] == 1, "unexpected report")
    build.verify(report, (48000, block, 4, cycles))
    text = payload.decode(errors="replace")
    checked = verify_mode(text, mode)
    memory = observations(text, mode, no_pss=no_pss, thread_snapshot=thread_snapshot)
    sidecar(prefix.with_suffix(".json"), proc.stdout, compressed)
    return {"pair": pair, "order": order, **checked, **memory, "p999_ns": report["finish"]["p999"],
            "deadline_misses": report["deadline_misses"], "caller_cpu_ns": report["caller_cpu_ns"],
            "scheduler_before": report["scheduler_before"], "scheduler_after": report["scheduler_after"],
            "pcm_sha256": report["pcm_sha256"], "state_sha256": report["state_sha256"]}


def sequence(order, pairs):
    for index in range(pairs):
        for slot, letter in enumerate(order if index % 2 == 0 else order[::-1], 1):
            yield index + 1, slot, MODES[letter]


def runner(studio, xvfb, out, execute=False, block_size=128, cycles=None, pairs=1, order="AB", long_seconds=None,
           *, no_pss=False, thread_snapshot=False):
    require(order in ("AB", "BA") and 1 <= pairs <= 5, "invalid experiment order")
    require(type(no_pss) is bool and type(thread_snapshot) is bool, "unexpected observation options")
    cycles = workload(block_size, cycles, long_seconds)
    studio = studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio), "choose an output outside Studio")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as directory:
        temp = Path(directory)
        stage(xvfb, temp / "Xvfb", XVFB_SHA, 0o755)
        files = runtime(studio, temp)
        build, idx = controls(temp, block_size)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "isolated.toml").write_text('["Gain.so"]\n')
        (temp / "shared.toml").write_text('["Gain.so"]\ngroup = "lab-gain-probe"\n')
        series = list(sequence(order, pairs))
        result = {"schema": 1, "executed": False, "runtime_files": files, "runtime_sha256": MANIFEST_SHA,
                  "packages": PACKAGES, "xvfb_sha256": XVFB_SHA, "fixture_sha256": idx["sha256"],
                  "source_sha256": SOURCES, "sample_rate": 48000, "block_size": block_size, "instances": 4,
                  "header_sha256": HEADER_SHA, "native_control": {key: value for key, value in
                      idx["runs"][0].items() if key != "file"},
                  "cycles": cycles, "series": series, "runs": []}
        if long_seconds is not None:
            result.update(long_seconds=long_seconds, timeout_seconds=TIMEOUT + long_seconds,
                          sidecar_compression="gzip")
        if no_pss or thread_snapshot:
            result["observation"] = {"pss": not no_pss, "thread_snapshot": thread_snapshot}
        if execute:
            for pair, slot, mode in series:
                print(f"Pair {pair} / {slot}: {mode}", file=sys.stderr, flush=True)
                result["runs"].append(run_one(temp, out, build, pair, slot, mode, block_size, cycles,
                                              long_seconds, no_pss=no_pss, thread_snapshot=thread_snapshot))
            result["executed"] = True
        (out / "report.json").write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--out", type=Path, required=True, help="new directory outside Studio")
    parser.add_argument("--xvfb", type=Path, required=True, help="path to the pinned Xvfb executable")
    parser.add_argument("--studio", type=Path, required=True, help="root of the assembled Studio tree")
    parser.add_argument("--execute", action="store_true", help="explicitly run the verified bridge in bwrap")
    parser.add_argument("--no-pss", action="store_true", help="wait without polling /proc during measured blocks")
    parser.add_argument("--thread-snapshot", action="store_true", help="group thread policies after warmup, before timing")
    parser.add_argument("--order", choices=("AB", "BA"), default="AB")
    parser.add_argument("--pairs", type=int, choices=range(1, 6), default=1)
    duration = parser.add_mutually_exclusive_group()
    duration.add_argument("--cycles", type=int, help="128..10000 blocks per side (default 128)")
    duration.add_argument("--long-seconds", type=int, help="300..600 seconds per side, gzip sidecars")
    parser.add_argument("--block-size", type=int, choices=(64, 128, 256), default=128)
    options = parser.parse_args()
    try:
        summary = runner(**vars(options))
        print(json.dumps({key: summary[key] for key in ("executed", "runtime_files", "block_size", "cycles",
                                                        "long_seconds", "observation", "series", "runs") if key in summary}))
    except subprocess.TimeoutExpired as error:
        sys.exit(f"wine_probe runner: {Path(error.cmd[0]).name} timed out after {error.timeout} seconds")
    except subprocess.CalledProcessError as error:
        sys.exit(f"wine_probe runner: {Path(error.cmd[0]).name} exited with code {error.returncode}")
    except (KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"wine_probe runner: {error}")
