# SPDX-License-Identifier: GPL-3.0-or-later
"""Bounded regression for ungrouped region edits, using the Linux Dummy backend."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE / "experiments"))
import pending_experiment as lab
from test_recording_span import audio_hashes


def run(work, prefix, seed, mode, count, library_dir):
    job = work / mode
    session = job / "Base"
    lab.stop.make_fixture(seed, session, count)
    env = lab.isolated_env(job, prefix)
    if library_dir:
        env["LD_LIBRARY_PATH"] = str(library_dir) + ":" + env["LD_LIBRARY_PATH"]
    args = [work / "native", session, str(count), mode]
    proc = subprocess.run(args, cwd=job, env=env, text=True, capture_output=True, timeout=30)
    marker = f"PASS {mode} {count}"
    lines = proc.stdout.splitlines()
    if (proc.returncode or lines.count(marker) != 1
            or any(tag in proc.stdout + proc.stderr for tag in ("[FATAL]", "[ERROR]"))):
        raise RuntimeError(f"{mode}: exit {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
    if mode == "capture":
        frames, = [int(s.split()[1]) for s in lines if s.startswith("CAPTURE ")]
        saved = lab.audio_state(session / "Base.ardour", count + 1)
        if frames <= 0 or len(audio_hashes(session, saved, frames)) != 2:
            raise ValueError("Missing or truncated stereo take")
        edited = [clip for clip in saved.regions.values() if clip["name"].startswith("Signal.")]
        if len(edited) != count or any(abs(float(clip["scale-amplitude"]) - .8) > 1e-6 for clip in edited):
            raise ValueError("Lost edits during capture")
    print(marker, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=lab.REPO, help="configured source tree with build/")
    parser.add_argument("--library-dir", type=Path, help="optional isolated build of libardour.so.3")
    parser.add_argument("--regions", type=int, default=96, help="size of the running Dummy case (64–10000)")
    args = parser.parse_args()
    if not 64 <= args.regions <= 10000:
        parser.error("Use 64–10000 regions")
    if args.library_dir:
        args.library_dir = args.library_dir.resolve()
        if not (args.library_dir / "libardour.so.3").is_file():
            parser.error("Missing libardour.so.3")
    lab.REPO = args.build_root.resolve()
    with tempfile.TemporaryDirectory(prefix="playlist-edits-") as tmp:
        work = Path(tmp)
        flag_test = work / "playlist-flags"
        subprocess.run(["c++", "-std=c++17", "-O2", "-pthread", "-I", HERE.parents[1] / "libs/ardour",
                        HERE / "test_playlist_edit_flag.cc", "-o", flag_test], check=True, timeout=60)
        subprocess.run([flag_test], check=True, timeout=10)
        # lab.build puts HERE first on its include path. Compile all the
        # Ardour declarations from this checkout, even with an external
        # tree providing generated headers and the bootstrap object.
        lab.HERE = HERE.parents[1] / "libs/ardour"
        prefix = lab.build(work, probe_source=(HERE / "test_playlist_edits.cc").read_text())
        pcm = lab.stop.test_pcm
        seed = pcm.seed_session(work, prefix / "bin", pcm.reference_audio()["24"])
        for mode, count in (("held", 96), ("running", args.regions), ("capture", 96)):
            run(work, prefix, seed, mode, count, args.library_dir)


if __name__ == "__main__":
    main()
