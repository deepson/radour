#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare Rust region audio with an installed libardour and synthetic stereo session."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "experiments"))
sys.dont_write_bytecode = True
import pending_experiment as lab


def render_saved(client, work, session, prefix):
    """Compare actual WAV content, never just XML or an exported meter."""
    import json
    import struct
    snapshot = session / "Base.ardour"
    original = snapshot.read_bytes()
    native = work / "native"
    sp.run([native, session, work / "reference.txt", work / "reference.f32", "read"],
           cwd=work, env=lab.isolated_env(work / "reopen", prefix), timeout=90, check=True)
    env = lab.isolated_env(work / "offline", prefix)
    for k in ("ARDOUR_DLL_PATH", "ARDOUR_CONFIG_PATH", "ARDOUR_DATA_PATH", "LD_LIBRARY_PATH"):
        env.pop(k)
    def run(*argv, success=True):
        proc = sp.run([client, *argv], env=env, cwd=work, text=True, capture_output=True, timeout=60)
        if (proc.returncode == 0) != success:
            raise RuntimeError(f"{argv}: {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        return proc.stdout
    reference = (work / "reference.txt").read_text().splitlines()
    track = reference[0]
    catalog = json.loads(run("--list-playlists", snapshot))
    assert catalog["rate"] == 48000 and not catalog["recovery"]
    assert [(t["id"], t["regions"]) for t in catalog["tracks"]] == [(track, 8)]
    def wave(path):
        wav = path.read_bytes()
        assert wav[:4] == b"RIFF" and wav[8:12] == b"WAVE"
        assert struct.unpack_from("<I", wav, 4)[0] + 8 == len(wav)
        pos = 12
        fmt = False
        while pos + 8 <= len(wav):
            kind, length = struct.unpack_from("<4sI", wav, pos)
            pos += 8
            if kind == b"fmt ":
                code, channels, hz, _, block, bits = struct.unpack_from("<HHIIHH", wav, pos)
                if code == 0xfffe:
                    code = struct.unpack_from("<H", wav, pos + 24)[0]
                assert (code, channels, hz, block, bits) == (3, 2, 48000, 8, 32)
                fmt = True
            if kind == b"data":
                assert fmt and pos + length <= len(wav)
                return wav[pos:pos + length]
            pos += length + (length % 2)
        raise AssertionError("missing PCM")
    with (work / "reference.f32").open("rb") as pcm:
        for i, line in enumerate(reference[1:]):
            a, b = map(int, line.split())
            out = work / f"render-{i}.wav"
            cmd = ["--render-playlist", snapshot, track, "--out", out, "--range", str(a), str(b)]
            run(*cmd)
            expected = pcm.read((b-a) * 8)
            samples = wave(out)
            assert len(samples) == len(expected) == (b-a) * 8
            if samples != expected:
                differences = [(a + j // 2, j % 2, left[0], right[0]) for j, (left, right) in enumerate(
                    zip(struct.iter_unpack("<f", samples), struct.iter_unpack("<f", expected)))
                    if struct.pack("<f", left[0]) != struct.pack("<f", right[0])]
                raise AssertionError(f"{len(differences)} playlist differences: {differences[:6]}")
            print(f"PASS saved Rust WAV [{a}, {b}): {len(samples)//4} exact channel samples", flush=True)
            run(*cmd, success=False)
            assert wave(out) == expected
        assert not pcm.read(1)
    assert snapshot.read_bytes() == original


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compile-only", action="store_true")
    parser.add_argument("--client", type=Path, help="also read and render a saved session using the Rust executable")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="radour-region-") as directory:
        work = Path(directory)
        prefix = lab.build(work, probe_source=(HERE / "region_audio.cc").read_text())
        for name in ("ardour", "evoral"):
            so = f"lib{name}.so"
            installed = prefix / "lib/ardour9" / so
            built = lab.REPO / "build/libs" / name / so
            digest = hashlib.sha256(installed.read_bytes()).hexdigest()
            if digest != hashlib.sha256(built.read_bytes()).hexdigest():
                raise RuntimeError(f"Install the current Waf build of {so} in the test prefix")
            print(so, digest, flush=True)
        if args.compile_only:
            return
        fixture = lab.stop.test_pcm
        seed = fixture.seed_session(work, prefix / "bin", fixture.reference_audio()["24"])
        session = work / "test" / "Base"
        lab.stop.make_fixture(seed, session, 1)
        meta = work / "regions.txt"
        pcm = work / "blocks.f32"
        sp.run(
            [work / "native", session, meta, pcm] + (["save"] if args.client else []), check=True, timeout=90,
            env=lab.isolated_env(work / "profile", prefix), cwd=work,
        )
        if args.client:
            render_saved(args.client.resolve(strict=True), work, session, prefix)
        sp.run(
            [lab.REPO / "rust-daw/dev.sh", "test", "--locked", "--release", "-p",
             "daw-lab-audio", "--test", "region_audio", "--", "--ignored", "--nocapture"],
            env=dict(os.environ, RADOUR_REGIONS=str(work)), cwd=lab.REPO, check=True,
        )


if __name__ == "__main__":
    main()
