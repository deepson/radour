#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-15. Repeatable deadline and PCM comparison with only the in-tree gain fixture."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess as sp
import tempfile

PROBE = Path(__file__).resolve().parents[1]/"wine_probe"
INCLUDE = PROBE.parents[2]/"libs/ardour"

# Use the same input banks, state round trip, timer and validation as the
# existing native probe. Only replace the wrapper in the disposable directory.
SCRIPT = """
set -eu
wine wineboot.exe -i
wineserver -w
mkdir -p /profile/wine/drive_c/VstPlugins
cp /probe/Gain.dll /profile/wine/drive_c/VstPlugins/
wineserver -p4
for variant in "$@"; do
  case "$variant" in
    native) ./native 48000 "$BLOCK" 4 "$CYCLES" ;;
    stock) cp /stock/libyabridge-chainloader-vst2.so wrappers/Gain.so
           PATH="/stock:$PATH" YABRIDGE_NO_QUICK_SCAN=1 ./run 48000 "$BLOCK" 4 "$CYCLES" ;;
    lab) cp /dsp/dawlab-host-vst2.so wrappers/Gain.so
         ./run 48000 "$BLOCK" 4 "$CYCLES" ;;
    *) exit 2 ;;
  esac
  sleep 0.8
done
wineserver -w
"""


def compile_fixture(probe):
    common = ["-O2", "-fno-fast-math", "-I", INCLUDE]
    c = ["-std=c11", *common, "-shared", PROBE/"gain.c"]
    sp.run(["x86_64-w64-mingw32-gcc", *c, "-ffreestanding", "-nostdlib",
            "-Wl,--entry,0,--no-insert-timestamp", "-o", "Gain.dll"], cwd=probe, check=True)
    sp.run(["gcc", *c, "-fPIC", "-o", "ProbeNative.so"], cwd=probe, check=True)
    # Observe the restored instances after the final timed block. Startup
    # logs alone can describe the earlier, already destroyed instances.
    shutil.copyfile(Path(__file__).with_name("observe.py"), probe/"observe.py")
    source = (PROBE/"host.cc").read_text()
    hook = "    const Scheduling after;"
    if source.count(hook) != 1:
        raise ValueError("Check probe measurement boundaries")
    (probe/"fixture.cc").write_text(source.replace(hook, hook + """
    check(!std::system("/usr/bin/python3 -I -B /probe/observe.py"), "observer");"""))
    for name, flags in (("native", []), ("run", ["-DLAB_PROBE_BRIDGE"])):
        sp.run(["g++", "-std=c++17", *common, *flags, probe/"fixture.cc", "-o", name,
                "-ldl", "-lcrypto"], cwd=probe, check=True)


def sandbox(opt, probe, profile, wrappers):
    env = dict(HOME="/profile", WINEPREFIX="/profile/wine", WINELOADER="/wine/bin/wine",
               WINESERVER="/wine/bin/wineserver", WINEDLLOVERRIDES="mscoree,mshtml=;winemenubuilder.exe=",
               WINEDEBUG="-all", LC_ALL="C.UTF-8", LAB_PROBE="sandbox", XDG_RUNTIME_DIR="/profile/run",
               DAWLAB_HOST_DIR="/dsp", PATH="/dsp:/wine/bin:/xbin:/usr/bin:/bin",
               DAWLAB_WINE_RT="1" if not opt.normal else "0",
               BLOCK=str(opt.block), CYCLES=str(opt.cycles))
    runtime = opt.gpui.resolve().parent/"DAW-Lab-Linux-67/runtime"
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--clearenv", "--dev", "/dev",
           "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run", "--bind", profile, "/profile",
           "--ro-bind", probe, "/probe", "--bind", wrappers, "/probe/wrappers"]
    if opt.rtkit:
        # RTKit identifies the requesting thread by its real TID on the bus.
        bus = "/run/dbus/system_bus_socket"
        cmd.extend(["--ro-bind", bus, bus])
    else:
        cmd.append("--unshare-pid")
    if Path("/dev/ntsync").exists():
        cmd.extend(["--dev-bind", "/dev/ntsync", "/dev/ntsync"])
    for p in ("/usr", "/bin", "/lib", "/lib64", "/etc"):
        cmd.extend(["--ro-bind", p, p])
    for src, dst in [((opt.wine or runtime/"wine").resolve(strict=True), "/wine"), (opt.gpui.resolve()/"host", "/dsp"),
                     (opt.xbin.resolve(), "/xbin")]:
        cmd.extend(["--ro-bind", src, dst])
    if opt.compare:
        cmd.extend(["--ro-bind", runtime/"yabridge", "/stock"])
    for k, v in env.items():
        cmd.extend(["--setenv", k, v])
    return cmd


DISPLAY = """
set -eu
export DISPLAY=:3
Xvfb :3 -screen 0 1280x720x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
for i in {1..100}; do
    if [[ -S /tmp/.X11-unix/X3 ]]; then break; fi
    sleep .03
done
[[ -S /tmp/.X11-unix/X3 ]] || { cat /tmp/xvfb.log >&2; exit 1; }
"""


def measure(opt, root, order):
    probe, profile = root/"probe", root/"private"
    probe.mkdir()
    (profile/"run").mkdir(mode=0o700, parents=True)
    compile_fixture(probe)
    wrappers = probe/"wrappers"
    wrappers.mkdir()
    (wrappers/"Gain.dll").symlink_to("/profile/wine/drive_c/VstPlugins/Gain.dll")
    for config in ("dawlab.toml", "yabridge.toml"):
        (wrappers/config).write_text('["*"]\ngroup="bench"\n')
    cmd = sandbox(opt, probe, profile, wrappers)
    cmd.extend(["--chdir", "/probe", "--", "bash", "-ec", DISPLAY + SCRIPT, "bench", *order])
    result = sp.run(cmd, text=True, capture_output=True,
                    timeout=120 + 2 * len(order) * opt.block * opt.cycles / 48000)
    if result.returncode:
        raise RuntimeError(result.stderr[-1800:])
    rows = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{"schema":')]
    policies = re.findall(r"DAW Lab DSP tid=\d+ source=(\w+) policy=(\d+) priority=(\d+)", result.stderr)
    observations = [json.loads(line[11:]) for line in result.stderr.splitlines() if line.startswith("ACTIVE_DSP ")]
    if len(observations) != len(rows):
        raise ValueError("Missing scheduler observations")
    for row, variant, observed in zip(rows, order, observations):
        host = "dawlab-wine.exe.so" if variant == "lab" else "yabridge-host.exe.so"
        if variant != "native" and (len(observed) != 4 or any(t[0] != host for t in observed)):
            raise ValueError(f"{variant}: unexpected DSP threads {observed}")
        row["active_dsp"] = observed
    return rows, policies


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, required=True)
    parser.add_argument("--xbin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--wine", type=Path, help="Wine root with bin/wine and bin/wineserver")
    parser.add_argument("--paired", action="store_true", help="compare two policies of this build via private JACK")
    parser.add_argument("--record-rejections", action="store_true",
                        help="retain complete loss measurements separately, finish series and exit 3 on new loss")
    parser.add_argument("--gui", action="store_true", help="show and verify all four Win32 editors")
    parser.add_argument("--record-flag", action="store_true",
                        help="simulate the VST transport recording flag, no file capture")
    parser.add_argument("--pairs", type=int, default=1, help="alternating AB/BA pairs (0 runs the native control only)")
    parser.add_argument("--results", type=Path, help="write and resume verified individual arms")
    parser.add_argument("--limit", type=int, help="maximum number of new arms, excluding the native check")
    parser.add_argument("--stop-file", type=Path, help="stop before the next arm if this file appears")
    parser.add_argument("--block", type=int, default=128, choices=[32, 64, 128, 256, 512, 1024])
    parser.add_argument("--cycles", type=int, default=2000)
    parser.add_argument("--compare", action="store_true", help="include the previous kit bridge as control")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--rtkit", action="store_true", help="expose the system bus to this synthetic test")
    mode.add_argument("--normal", action="store_true", help="disable DAW Lab priority requests")
    opt = parser.parse_args()
    if not 1 <= opt.cycles <= 1000000:
        parser.error("Choose between 1 and 1000000 blocks")
    if opt.paired:
        if opt.compare or opt.block not in (64, 128, 256, 512, 1024) or not 0 <= opt.pairs <= 100:
            parser.error("--paired requires block 64..1024, 0..100 pairs and no --compare")
        if opt.limit is not None and (not opt.results or opt.limit < 1):
            parser.error("--limit requires a positive count and --results")
        if opt.record_rejections and not opt.results:
            parser.error("--record-rejections requires --results")
        import paired
        paired.run(opt, sandbox, DISPLAY)
        return
    if opt.record_flag or opt.record_rejections or opt.gui or opt.results or opt.pairs != 1 or opt.limit or opt.stop_file:
        parser.error("use --paired for the JACK series options")
    order = ["native", "stock", "lab", "lab", "stock"] if opt.compare else ["native", "lab"]
    with tempfile.TemporaryDirectory() as tmp:
        rows, policies = measure(opt, Path(tmp), order)
    if len(rows) != len(order):
        raise ValueError(f"Only {len(rows)} probe reports for {len(order)} cases")
    for row, variant in zip(rows, order):
        if row["dropped"] or row["cycles"] != opt.cycles or row["scheduler_before"] != row["scheduler_after"]:
            raise ValueError("Incomplete measurement or changed caller scheduling")
        if (row["pcm_sha256"] != rows[0]["pcm_sha256"] or row["state_sha256"] != rows[0]["state_sha256"]
                or row["state_sha256"] != row["restored_sha256"]):
            raise ValueError("PCM/state mismatch")
        row["backend"] = variant
        row.pop("finish_ns")
    print(json.dumps({"runs": rows, "dsp_policy_observations": policies}, indent=2))


if __name__ == "__main__":
    main()
