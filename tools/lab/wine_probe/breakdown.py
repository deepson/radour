#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Fixed 4 × Gain throughput control for native Linux, direct Wine and two yabridge modes."""
import argparse
from collections import Counter
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
RUNNER = "bec986eac0efc20c6abaabcff5b0ef920270f28eeb09546fcdbf0517c17147bd"
SOURCE = "04b92b64b43b67218172195f0011f4d4787706a6718bc1b00ea93a9c5be4cf17"
OBSERVER = "0ac48441bd1ca04d6b909786a56598fa8ab30eb6f0d3a3499312e9712b262960"
PINNED = {
    "Direct.exe": "9faee3afd7003d5d526ce8568c60b258aaf0088fffa90d9ad154b1c86396a51a",
    "native": "d4bc096b7a9fd703005c7f110a20211cc96fe42232fffa2ae8f1ebbd22086d69",
    "bridge": "e735ac51db130051d52b1692d650b45a29ca3d9ef86b862c261e390d0ee4ecd2",
    "ProbeNative.so": "ea4037a08b9ad2923f9939b8749b4abafab10c8c4bcc73de4b8583b854a24740",
}
IMPORTS = {"ExitProcess", "FreeLibrary", "GetModuleFileNameW", "GetProcAddress", "GetStdHandle",
           "LoadLibraryExW", "QueryPerformanceCounter", "QueryPerformanceFrequency", "ReadFile", "WriteFile",
           "lstrcmpiW"}
MODES = ("native", "direct", "isolated", "shared")
ROLES = ("loader", "direct", "bridge", "wineserver", "wine_client", "display")
LABELS = ("primary", "audio_hint", "rpc_hint", "win32_hint", "stdio_hint", "other")
CYCLES = 8192
LENGTH = 32 + 17 * 1024 + (256 + CYCLES) * 8


def check(ok, why):
    if not ok:
        raise ValueError(why)


def pinned_runner():
    path = HERE / "runner.py"
    check(not path.is_symlink() and hashlib.sha256(path.read_bytes()).hexdigest() == RUNNER, "review runner.py")
    spec = importlib.util.spec_from_file_location("pinned_runner", path)
    tool = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tool)
    return tool


runner = pinned_runner()


def verify_pe(exe, env):
    check(runner.sha(exe) == PINNED["Direct.exe"], "unexpected direct host build")
    result = subprocess.check_output(["/usr/bin/x86_64-w64-mingw32-objdump", "-p", exe],
                                     env=env, cwd=exe.parent, timeout=15).decode()
    check("file format pei-x86-64" in result and re.findall(r"DLL Name: (\S+)", result) == ["KERNEL32.dll"],
          "unexpected direct host dependencies")
    names = re.findall(r"^\s*[a-f0-9]+\s+<none>\s+[a-f0-9]+\s+(\w+)\s*$", result, re.M)
    check(len(names) == len(IMPORTS) and set(names) == IMPORTS, "unexpected PE imports")
    data = exe.read_bytes()
    for path in (r"Z:\probe\fixture\Gain.dll", r"Z:\probe\Direct.exe"):
        check((path + "\0").encode("utf-16le") in data, "fixed path missing from direct host")


def compile_hosts(temp, env):
    target = temp / "probe"
    runner.stage(HERE / "breakdown_host.c", target / "breakdown_host.c", SOURCE)
    runner.stage(HERE / "breakdown_observer.py", temp / "breakdown_observer.py", OBSERVER)
    include = temp / "tree/libs/ardour"
    check(runner.sha(temp / "tree" / runner.HEADER) == runner.HEADER_SHA, "unexpected ABI header")
    flags = ["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-fno-fast-math",
             "-I", include, "breakdown_host.c"]
    pe = ["/usr/bin/x86_64-w64-mingw32-gcc", *flags, "-ffreestanding", "-nostdlib",
          "-Wl,--entry,ProbeMain,--subsystem,console,--no-insert-timestamp", "-s", "-o", "Direct.exe", "-lkernel32"]
    for cmd in (pe, ["/usr/bin/gcc", *flags, "-s", "-o", "native", "-ldl"],
                ["/usr/bin/gcc", *flags, "-DLAB_BREAKDOWN_BRIDGE", "-s", "-o", "bridge", "-ldl"]):
        subprocess.run(cmd, check=True, env=env, cwd=target, timeout=30, stdin=subprocess.DEVNULL)
    verify_pe(target / "Direct.exe", env)
    for name in ("native", "bridge"):
        check(runner.sha(target / name) == PINNED[name], f"unexpected {name} host build")


def timing(ticks, frequency):
    ordered = sorted(ticks)
    return {key: (ordered[(len(ticks)*p + 999)//1000 - 1] * 10**9 + frequency//2) // frequency
            for key, p in (("p50", 500), ("p99", 990), ("p999", 999), ("max", 1000))}


def envelope(payload):
    check(len(payload) == LENGTH, "invalid response size")
    frequency, elapsed, *params = struct.unpack_from("<QQ4f", payload)
    check(0 < frequency <= 10**11 and 0 < elapsed < 150 * frequency, "invalid clock range")
    check(params == [.5, 1, .5, 1], "Gain restore mismatch")
    pcm = hashlib.sha256()
    for b in range(17):
        expected = struct.pack("<256f", *[((73*i + 59*b + 31*(i//128)) % 1023 - 511)/2048 for i in range(256)])
        block = payload[32+b*1024:32+(b+1)*1024]
        check(block == expected, "Gain reference differs")
        pcm.update(block)
    ticks = struct.unpack_from(f"<{256+CYCLES}Q", payload, 32 + 17*1024)
    baseline, work = ticks[:256], ticks[256:]
    check(0 < sum(work) <= elapsed and max(baseline) < frequency * 150, "invalid counter sequence")
    return {"clock_hz": frequency, "wall_ns": elapsed * 10**9 // frequency, "zero_ticks": work.count(0),
            "clock_pair_ns": timing(baseline, frequency), "chain_ns": timing(work, frequency),
            "pcm_17_banks_sha256": pcm.hexdigest(), "restored_sha256": hashlib.sha256(payload[16:32]).hexdigest(),
            "timing_histogram_ticks": sorted(Counter(work).items())}


def sandbox(temp, mode):
    check(mode in MODES, "unexpected run mode")
    # Keep only the approved mounts for this arm. The direct host receives no chainloader.
    base = runner.sandbox(temp, "shared" if mode == "shared" else "isolated", 128, 128)
    dynamic = base.index("/xvfb") - 2
    check(base[dynamic:dynamic+3] == ["--ro-bind", str(temp / "Xvfb"), "/xvfb"], "unexpected mount plan")
    cmd = base[:dynamic]
    def mount(src, dst):
        cmd.extend(["--ro-bind", str(temp / src), dst])
    mount("breakdown_observer.py", "/probe/breakdown.py")
    if mode == "native":
        mount("probe/native", "/probe/host")
        mount("probe/ProbeNative.so", "/probe/ProbeNative.so")
    else:
        mount("Xvfb", "/xvfb")
        mount("runtime/wine", "/runtime/wine")
        mount("probe/Gain64.dll", "/probe/fixture/Gain.dll")
        if mode == "direct":
            mount("probe/Direct.exe", "/probe/Direct.exe")
        else:
            mount("probe/bridge", "/probe/host")
            mount("runtime/yabridge", "/runtime/yabridge")
            mount("runtime/yabridge/libyabridge-chainloader-vst2.so", "/probe/wrappers/Gain.so")
            mount(mode + ".toml", "/probe/wrappers/yabridge.toml")
            cmd += ["--symlink", "/runtime/yabridge", "/profile/share/yabridge",
                    "--symlink", "../fixture/Gain.dll", "/probe/wrappers/Gain.dll"]
    cut = base.index("--")
    cmd += base[base.index("--chdir"):cut]
    if mode in ("native", "direct"):
        cmd[cmd.index("PATH")+1] = "/runtime/wine/bin:/usr/bin:/bin" if mode == "direct" else "/usr/bin:/bin"
    boot, marker, _ = runner.BOOT.partition("exec /usr/bin/python3")
    check(marker and "--bind" not in cmd and "--unshare-all" in cmd, "incorrect sandbox")
    if mode == "native":
        boot = "ulimit -c 0\numask 077\n"
    return cmd + ["--", "/bin/bash", "-euc", boot + 'exec /usr/bin/python3 -IB /probe/breakdown.py "$1"',
                  "breakdown", mode]


def natural(n):
    check(type(n) is int and 0 <= n < 2**63, "invalid count")
    return n


def validate(obs, mode):
    check(set(obs) == {"schema", "mode", "tick_hz", "phases", "warmup", "work"} and
          obs["schema"] == 1 and obs["mode"] == mode and natural(obs["tick_hz"]) > 0
          and len(obs["phases"]) == 3, "invalid observation")
    issues, counts = set(), []
    for s in obs["phases"]:
        check(set(s) == {"processes", "policies", "scan_ns", "missed"} and natural(s["scan_ns"]) > 0,
              "invalid phase")
        if natural(s["missed"]):
            issues.add("incomplete_snapshot")
        procs = s["processes"]
        check(set(procs) <= set(ROLES) and all(natural(n) > 0 for n in procs.values()), "invalid roles")
        check(procs.get("bridge", 0) == {"isolated": 4, "shared": 1}.get(mode, 0), "unexpected bridge process count")
        check(procs.get("direct" if mode == "direct" else "loader") == 1, "missing benchmark host")
        counter, totals = Counter(), Counter()
        policies = set()
        for role, hint, policy, priority, nice, n in s["policies"]:
            check(role in procs and hint in LABELS and natural(policy) <= 2**31 - 1 and
                  natural(priority) <= 99 and type(nice) is int and -20 <= nice <= 19
                  and natural(n) > 0, "invalid task group")
            group = role, hint, policy, priority, nice
            check(group not in policies, "duplicate task group")
            policies.add(group)
            counter[role, hint] += n
            totals[role] += n
        for role, count in procs.items():
            check(counter[role, "primary"] <= count and totals[role] + s["missed"] >= count,
                  "inconsistent process totals")
        counts.append(counter)
    for i, stage in enumerate(("warmup", "work")):
        d = obs[stage]
        check(set(d) == {"appeared", "disappeared", "changed", "groups"}, "invalid observation interval")
        a, b = counts[i:i+2]
        changed = natural(d["changed"])
        common = Counter()
        for role, hint, n, user, kernel, sampled, run, wait, slices in d["groups"]:
            check(role in ROLES and hint in LABELS and (role, hint) not in common, "invalid interval group")
            check(0 < natural(n) and natural(sampled) <= n, "invalid coverage")
            for value in (user, kernel, run, wait, slices):
                natural(value)
            check(sampled or not (run or wait or slices), "counters without samples")
            common[role, hint] += n
            if sampled != n:
                issues.add("schedstat_unavailable")
        check(common <= a and common <= b and common.total()+changed+natural(d["disappeared"]) == a.total()
              and common.total()+changed+natural(d["appeared"]) == b.total(), "inconsistent thread totals")
        if changed or d["appeared"] or d["disappeared"]:
            issues.add("task_churn")
    if not any(row[7] for row in obs["work"]["groups"]):
        issues.add("no_observed_wait_or_disabled_accounting")
    return sorted(issues)


def one(temp, out, mode, index):
    with (out / f"{index:02d}-{mode}.log").open("xb") as err:
        proc = subprocess.run(sandbox(temp, mode), timeout=150, cwd=temp, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=err, check=True)
    check(LENGTH < len(proc.stdout) <= LENGTH + 1024**2, "response bound")
    audio = envelope(proc.stdout[:LENGTH])
    obs = json.loads(proc.stdout[LENGTH:])
    issues = validate(obs, mode)
    result = {"mode": mode, "observation": obs, "issues": issues, **audio}
    if mode in runner.HOSTING:
        log = (out / f"{index:02d}-{mode}.log").read_text(errors="replace")
        result["hosting"] = runner.verify_mode(log, mode)
    return result


def sequence(modes, rounds):
    check(modes in ("all", *MODES) and type(rounds) is int and 1 <= rounds <= 3, "unexpected workload")
    group = MODES if modes == "all" else (modes,)
    return [mode for r in range(rounds) for mode in (group if r%2 == 0 else group[::-1])]


def run(studio, xvfb, out, execute=False, modes="all", rounds=1):
    tasks = sequence(modes, rounds)
    studio = studio.resolve(strict=True)
    check(not out.resolve().is_relative_to(studio), "choose output outside Studio")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as name:
        temp = Path(name)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        files = runner.runtime(studio, temp)
        build, idx = runner.controls(temp, 128)
        check(idx["sha256"]["ProbeNative.so"] == PINNED["ProbeNative.so"], "native reference changed")
        env = build.environment(temp)
        compile_hosts(temp, env)
        raw = subprocess.check_output([temp / "probe/native"], cwd=temp / "probe",
                                      env=env, input=b"!!!", timeout=15)
        check(raw.startswith(b"LWD"), "native barrier sequence")
        control = envelope(raw[3:])
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "isolated.toml").write_text('["Gain.so"]\n')
        (temp / "shared.toml").write_text('["Gain.so"]\ngroup = "lab-gain-probe"\n')
        result = {"schema": "lab-breakdown-v1", "executed": False, "runtime_files": files,
                  "runtime_sha256": runner.MANIFEST_SHA, "runner_sha256": RUNNER, "gain_sha256": runner.GAIN_SHA,
                  "source_sha256": SOURCE, "observer_sha256": OBSERVER, "xvfb_sha256": runner.XVFB_SHA,
                  "fixture_sha256": PINNED, "cycles": CYCLES, "block_size": 128, "instances": 4, "sample_rate": 48000,
                  "sequence": tasks, "native_control": control, "runs": []}
        if execute:
            for index, mode in enumerate(tasks, 1):
                print(f"{index}/{len(tasks)} {mode}", file=sys.stderr, flush=True)
                result["runs"].append(one(temp, out, mode, index))
                (out / f"{index:02d}-{mode}.json").write_text(json.dumps(result["runs"][-1]) + "\n")
            result["executed"] = True
        (out / "report.json").write_text(json.dumps(result) + "\n")
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for flag in ("studio", "xvfb", "out"):
        parser.add_argument("--" + flag, type=Path, required=True)
    parser.add_argument("--execute", action="store_true", help="explicitly run selected modes inside bwrap")
    parser.add_argument("--modes", choices=("all", *MODES), default="all")
    parser.add_argument("--rounds", type=int, choices=(1, 2, 3), default=1)
    try:
        report = run(**vars(parser.parse_args()))
        print(json.dumps({k: report[k] for k in ("executed", "sequence", "fixture_sha256", "runtime_files")}))
    except subprocess.SubprocessError:
        sys.exit("build or execution failed, check the per-run log")
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(str(error))
