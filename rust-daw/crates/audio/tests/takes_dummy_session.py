# SPDX-License-Identifier: GPL-3.0-or-later
"""Capture full Dummy input periods for replay through Rust start_aligned.

Use only a private scratch directory. The standard record_guard_edges probe
performs its complete session, XML, PCM, reopen and history checks. This
observer adds two preallocated buffers in a *copy* of that probe, never in
libardour. Run prepare and run separately so live time can be isolated.
"""
import argparse
import hashlib
import json
from pathlib import Path
import resource
import shutil
import stat
import sys
import xml.etree.ElementTree as ET


PERF = Path(__file__).resolve().parents[4] / "tools/lab/perf"
sys.path.insert(0, str(PERF))
import record_guard as guard
import record_guard_edges as edges


CASES = [f"safe-{size}" for size in edges.BLOCKS] + ["aligned-256", "plus-one-256"]
META = ".takes-dummy-setup.json"
PROBE = "record_guard_edges.h"


def observe(text):
    def insert(marker, code):
        nonlocal text
        guard.require(text.count(marker) == 1, f"review observer insertion at {marker!r}")
        text = text.replace(marker, code + "\n\t" + marker)

    insert("array<array<Sample, duration>, 2> reference;", """
    array<array<Sample, 32768>, 2> raw;
    samplepos_t raw_start = 0;
    samplecnt_t raw_count = 0;""")
    # Start on a full input cycle well after the initial latency pre-roll.
    # Do not use the reported capture latency to choose the raw boundary.
    insert("auto const from = max<samplepos_t> (pos - block, begin);", """
        if (pos > punch_in - 2048) {
            if (!p->raw_count) {
                p->raw_start = pos - block;
            }
            if (p->raw_start + p->raw_count != pos - block ||
                Port::cycle_nframes () != block || p->raw_count + block > 32768) {
                p->discontinuity = true;
            } else {
                for (size_t i = 0; i < ports.size (); ++i) {
                    copy_n (ports[i]->_data, block, p->raw[i].data () + p->raw_count);
                }
                p->raw_count += block;
            }
        }""")
    # Files are opened only after the feedback handler is disconnected.
    insert('ofstream ref ("input-" + to_string (trial)', """
        check (p.raw_count > 0 && p.raw_start + p.raw_count == p.stop_at, "Raw input clock");
        ofstream raw ("raw-" + to_string (trial) + "-" + to_string (i) + ".f32", ios::binary);
        raw.write (reinterpret_cast<const char*> (p.raw[i].data ()), p.raw_count * sizeof (Sample));
        raw.close ();
        check (!!raw, "Writing complete periods failed");
        cout << "RAW " << trial << ' ' << i << ' ' << p.raw_start << ' ' << p.stop_at << endl;""")
    return text


def hash_file(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def prepare(work, root):
    work.mkdir(mode=0o700)
    probe = work / "observer"
    probe.mkdir()
    shutil.copyfile(PERF / "record_guard.cc", probe / "record_guard.cc")
    (probe / PROBE).write_text(observe((PERF / PROBE).read_text()))
    guard.HERE = probe
    prefix = guard.build(root, work, edges=True)
    names = ("libardour.so.3", "native", "delay.lv2/delay.so", "delay.lv2/manifest.ttl")
    setup = {"prefix": str(prefix), "hashes": {name: hash_file(work / name) for name in names}}
    (work / META).write_text(json.dumps(setup))
    print("Probe ready, libardour SHA256", setup["hashes"]["libardour.so.3"])


def run(work, name):
    guard.require(work.is_dir() and not stat.S_IMODE(work.stat().st_mode) & 0o077,
                  "expected a private probe directory")
    setup = json.loads((work / META).read_text())
    for item, digest in setup["hashes"].items():
        guard.require(hash_file(work / item) == digest, f"changed probe file {item}")
    mode, size = name.rsplit("-", 1)
    block = int(size)
    edges.check_case(work, Path(setup["prefix"]), mode, block)
    case = work / name
    # Native stage 1 already checked source IDs and Undo/Redo after reopening.
    log = (case / "profile-0/log.txt").read_text().splitlines()
    clips = [tuple(l.split()[2:]) for l in log if l.startswith("CLIP ")]
    rows = guard.manifest(ET.parse(case / "reopened.xml").getroot(), clips,
                          captured_frames=edges.END - edges.START)
    stop, _, _ = edges.boundary(block, mode)
    cue = {"aligned": 3805, "plus-one": 3804}.get(mode, edges.CUE)
    begin = cue + ((edges.START - 2048 - cue) // block) * block
    for i in range(4):
        trial, channel = i // 2 + 1, i % 2
        expected = f"RAW {trial} {channel} {begin} {stop}"
        guard.require(log.count(expected) == 1, f"raw clock did not match {expected}")
        raw = case / f"raw-{trial}-{channel}.f32"
        guard.require(raw.stat().st_size == (stop - begin) * 4, "incomplete raw periods")
    index = {"block": block, "begin": begin, "stop": stop, "files": [row[-1] for row in rows]}
    (case / "replay.json").write_text(json.dumps(index))
    print(f"PASS captured {name} full periods {begin}..{stop} for two stereo takes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    build = sub.add_parser("prepare")
    build.add_argument("work", type=Path)
    build.add_argument("--build-root", required=True, type=Path)
    trial = sub.add_parser("run")
    trial.add_argument("work", type=Path)
    trial.add_argument("case", choices=CASES)
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if args.action == "prepare":
        prepare(args.work.resolve(), args.build_root.resolve())
    else:
        run(args.work.resolve(), args.case)


if __name__ == "__main__":
    main()
