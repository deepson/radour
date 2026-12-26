# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure record-stop and the pending save on a synthetic 48 kHz session.
Requires the configured Linux build and matching DAWLab installation.
Use a tmpfs scratch directory to limit physical writes on large runs.
"""
import argparse
import ast
import copy
import csv
import math
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
sys.dont_write_bytecode = True
import test_pcm  # Reuse the isolated synthetic stereo session generator.

COLUMNS = ("initial", "peaks", "trial", "regions_before", "block", "frames",
           "xml_bytes", "arm_us", "region_us", "peak_signal_us", "pass_us",
           "request_us", "save_us", "total_us", "save_cpu_us")
HEADER = "regions peaks | p50/p95/max (ms) | record-pass pending-save stop-through-save arm"


def compile_probe(binary):
    # Reuse ABI flags and the stock session utility bootstrap, including its
    # "None (Dummy)" backend. Only the probe is compiled. No Waf invocation.
    cache = {}
    for line in (REPO / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "PREFIX") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    prefix = Path(cache["PREFIX"])
    lib = prefix / "lib/ardour9"
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations"]
    flags += ["-D" + d for d in cache["DEFINES"]]
    includes = ["session_utils", "libs", "build/libs", "build/libs/ardour", "build/libs/pbd"]
    for folder in ("libs", "libs/tk"):
        includes.extend(str(p.relative_to(REPO)) for p in (REPO / folder).iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(value)
    flags += ["-I" + p for p in dict.fromkeys(includes)]
    flags += [HERE / "stop_probe.cc", "build/session_utils/common.cc.1.o",
              "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
              "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    flags += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                     text=True).split()
    subprocess.run(flags + ["-o", binary], cwd=REPO, check=True)
    return prefix


def make_fixture(seed, session, count):
    shutil.copytree(seed, session)
    xml = ET.parse(session / "Base.ardour")
    counter = int(xml.getroot().get("id-counter"))
    ticks = int(xml.find("TempoMap").get("superclocks-per-second")) // test_pcm.RATE
    playlist = xml.find("Playlists/Playlist")
    original = playlist.find("Region")
    playlist.remove(original)
    # Reuse one stereo WAV. The first minute is clear for the actual takes.
    start = test_pcm.RATE * 60
    length = test_pcm.RATE // 10
    for i in range(count):
        node = copy.deepcopy(original)
        counter += 1
        node.set("id", str(counter))
        node.set("name", f"Signal.{i + 1}")
        node.set("length", f"a{length * ticks}@a{(start + i * length) * ticks}")
        playlist.append(node)
    xml.getroot().set("id-counter", str(counter))
    xml.find("Locations/Location").set("end", f"a{(start + count * length) * ticks}")
    for opt in ("use-region-fades", "use-transport-fades", "use-monitor-fades"):
        xml.find(f'Config/Option[@name="{opt}"]').set("value", "1")
    xml.write(session / "Base.ardour", encoding="utf-8", xml_declaration=True)
    (session / ".dawlab-stop-probe").touch()


def run_case(job, binary, prefix, seed, count, repeats, peaks, roll_frames):
    session = job / "Base"
    make_fixture(seed, session, count)
    lib = prefix / "lib/ardour9"
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C", "TZ": "UTC",
           "LD_LIBRARY_PATH": str(lib), "ARDOUR_DLL_PATH": str(lib),
           "ARDOUR_DATA_PATH": str(prefix / "share/ardour9"),
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "VAMP_PATH": str(lib / "vamp")}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH",
                "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        directory = job / key
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    cmd = [binary, session, str(count), str(repeats), str(peaks), str(roll_frames)]
    proc = subprocess.run(cmd, cwd=job, env=env, text=True, capture_output=True,
                          timeout=max(120, repeats * 20))
    if proc.returncode or "[ERROR]" in proc.stdout:
        raise RuntimeError(f"Native probe exited with {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
    rows = []
    for line in proc.stdout.splitlines():
        if line.startswith("TRIAL "):
            fields = line.split()[1:]
            if len(fields) != len(COLUMNS):
                raise ValueError(f"Malformed probe result {line}")
            rows.append(dict(zip(COLUMNS, map(int, fields))))
    if [r["trial"] for r in rows] != list(range(repeats + 1)):
        raise ValueError("Incomplete trial sequence")
    generated = [p for p in (session / "peaks").glob("*.peak") if p.stat().st_size]
    if (peaks and len(generated) < 2 * len(rows)) or (not peaks and generated):
        raise ValueError("Unexpected peak file count")
    return rows


def summary(rows):
    # Trial zero warms each fresh engine. Percentiles use the nearest rank.
    measured = [row for row in rows if row["trial"]]
    def quantiles(key):
        data = sorted(row[key] / 1000 for row in measured)
        return "/".join(f"{data[math.ceil(q * len(data)) - 1]:.2f}" for q in (0.50, 0.95, 1))
    print(rows[0]["initial"], rows[0]["peaks"],
          *(quantiles(k) for k in ("pass_us", "save_us", "total_us", "arm_us")), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--regions", type=int, nargs="+", default=[10, 100, 1000, 10000])
    parser.add_argument("--repeats", type=int, default=20)
    parser.add_argument("--roll-frames", type=int, default=4096,
                        help="minimum transport advance per take, before latency compensation")
    parser.add_argument("--peaks", choices=("both", "on", "off"), default="both")
    parser.add_argument("--scratch", type=Path, help="existing work directory, preferably tmpfs")
    parser.add_argument("--csv", type=Path, help="new file for raw microsecond timings, including warm-up")
    parser.add_argument("--report", type=Path, help="only summarize a previous CSV, no native build needed")
    args = parser.parse_args()
    if args.report:
        groups = {}
        with args.report.open(newline="") as fp:
            for record in csv.DictReader(fp):
                row = {k: int(record[k]) for k in COLUMNS}
                groups.setdefault((row["initial"], row["peaks"]), []).append(row)
        print(HEADER)
        for rows in groups.values():
            summary(rows)
        return
    if not 1 <= args.repeats <= 200 or any(n < 1 or n > 10000 for n in args.regions):
        parser.error("Use 1–200 repeats and 1–10000 initial regions")
    if not 2048 <= args.roll_frames <= 480000 or (args.repeats + 1) * (args.roll_frames + 2048) > 60 * test_pcm.RATE:
        parser.error("Use 2048–480000 frames per take and keep all takes within the first minute")
    modes = {"on": (1,), "off": (0,), "both": (1, 0)}[args.peaks]
    with tempfile.TemporaryDirectory(prefix="stop-probe-", dir=args.scratch) as tmp:
        work = Path(tmp).resolve()
        binary = work / "stop_probe"
        prefix = compile_probe(binary)
        seed = test_pcm.seed_session(work, prefix / "bin", test_pcm.reference_audio()["24"])
        print(f"Engine prefix {prefix}, scratch {work}, {args.repeats} measured passes per case")
        print(HEADER)
        with (args.csv or work / "timings.csv").open("x", newline="") as fp:
            writer = csv.DictWriter(fp, fieldnames=COLUMNS, lineterminator="\n")
            writer.writeheader()
            for count in args.regions:
                for peaks in modes:
                    with tempfile.TemporaryDirectory(dir=work) as job:
                        rows = run_case(Path(job), binary, prefix, seed, count, args.repeats,
                                        peaks, args.roll_frames)
                        writer.writerows(rows)
                        fp.flush()
                        summary(rows)


if __name__ == "__main__":
    main()
