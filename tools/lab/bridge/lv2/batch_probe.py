# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux offline WAV batch acceptance. Only private patched sources and synthetic audio."""
import argparse
import hashlib
import math
import re
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

import bootstrap
import core_probe
import session
from core_probe import identity, require

HERE = Path(__file__).resolve().parent


def stage(work, tree):
    core_probe.stage(work, tree)
    src = work / "src"
    header = "libs/ardour/ardour/export_handler.h"
    shutil.copyfile(tree / header, src / header)
    shutil.copyfile(HERE / "wav_batch.h", src / "tools/lab/bridge/lv2/wav_batch.h")
    subprocess.run(["git", "apply", "--no-index", "--whitespace=error-all", HERE / "fail-closed-batch.patch"],
                   cwd=src, env={"PATH": "/usr/bin:/bin", "HOME": str(work), "LC_ALL": "C"}, check=True)
    # The production CLI supports a single output. Only the private test
    # caller queues two ranges x two formats in one real ExportHandler.
    cli = src / "session_utils/export.cc"
    text = cli.read_text()
    start = text.index("\tsession->get_export_handler()->add_export_config (tsp,")
    end = text.index("\tstd::shared_ptr<ARDOUR::ExportStatus> status", start)
    includes = "#include <sys/resource.h>\n#include <sys/stat.h>\n#include <csignal>\n"
    driver = (HERE / "batch_driver.inc").read_text()
    # Outside the private D9 test selection run the original D8 CLI body.
    branch = ('\tPBD::ScopedConnection exported;\n\tif (std::getenv ("D9_TRIAL")) {\n'
              + driver + "\n\t} else {\n" + text[start:end] + "\t}\n")
    cli.write_text(includes + text[:start] + branch + text[end:])


def trial(root, box, build, mode, kind):
    case = root / (mode + "-" + kind)
    out = case / "out"
    out.mkdir(parents=True)
    (case / "empty").mkdir()
    shutil.copytree(root / "case/Voice", case / "Voice")
    paths = dict(direct=root / "reference", isolated=root / "lv2", crash=root / "peers/crash")
    snapshot = ("direct" if kind == "direct" else "isolated") + "-insert-saved"
    names = [f"{span}_{fmt}.wav" for span in ("A", "B") for fmt in ("Raw", "Peak")]
    if "single" in mode:
        names = names[:2]
    if "short" in mode:
        names = names[:2] + ["B.wav"]
    prior = root / "case/direct-insert-saved.wav"
    original = {}
    for name in names:
        dest = out / name
        if "blocked" in mode and name == "A_Peak.wav":
            dest.mkdir()
            dest = dest / "protected.wav"
        if "absent" not in mode:
            original[dest] = identity(shutil.copyfile(prior, dest))
    binds = session.runtime(box, bootstrap.package(box))
    for file in ("libardour.so.3", "utils/dawlab9-export"):
        binds[binds.index("/pkg/" + file) - 1] = build / Path(file).name
    source = case / "Voice/interchange/Voice/audiofiles/test.wav"
    source_stamp = identity(source)
    cmd = session.sandbox(case, binds, "trial", paths[kind])
    cmd += ["--setenv", "LD_BIND_NOW", "1", "--setenv", "D9_TRIAL", mode,
            "/pkg/utils/dawlab9-export", "-s", "48000", "-b", "float", "-o",
            "/case/out/unused.wav", "/case/Voice", snapshot]
    result = subprocess.run(cmd, cwd=case, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30)
    log = result.stdout.decode(errors="replace")
    legacy = mode.startswith("legacy")
    fail = next((token for token in ("late", "short", "blocked", "duplicate", "unsupported")
                 if token in mode), None)
    label = case.name
    require(result.returncode == int(fail is not None) and ("* Done." in log) == (fail is None), label, log)
    if fail:
        reason = dict(late="code -2, block 137, frame 137216", short="Export post-processing failed",
                      blocked="Export post-processing failed" if legacy else "Not a writable single-link",
                      duplicate="Duplicate WAV destination", unsupported="Unsupported WAV batch configuration")
        require(reason[fail] in log, label, log)
    require(source_stamp == identity(source), label + " changed input")
    require(not list(case.rglob(".ardour-export-*")), label + " staging debris")
    require(not list((case / "Voice/export").iterdir()), label + " intermediate normalization file")
    expected = set(names) if not fail else set()
    if fail and legacy:
        expected = {"A_Raw.wav"} if fail == "blocked" else {"A_Raw.wav", "A_Peak.wav"}
    require({p.name for p, stamp in original.items() if stamp != identity(p)} ==
            (expected if original else set()), label + " unexpected replacement", log)
    require({p.name for p in out.iterdir()} == (set(names) if original else expected), label + " wrong outputs")
    if "blocked" in mode:
        require({p.name for p in (out / "A_Peak.wav").iterdir()} == {"protected.wav"}, label)
    notices = re.findall(r"D9 exported ([AB]) /case/out/(\w+\.wav) (\d+)", log)
    # D8 publishes the first range early. When publishing one of two files
    # fails its early rename is real even though no notification was sent.
    announced = set() if fail == "blocked" else expected
    require(sorted(notices) == sorted((name[0], name, "0" if name[0] == "A" else "16384") for name in announced)
            and log.count("D9 exported ") == len(announced), label + " wrong notifications", log)
    partial = len(re.findall(r"D9 exported .*? partial", log))
    require(partial == (2 if legacy and announced else 0), label + " premature notifications", log)
    pcm = {}
    for name in expected:
        data = session.d6.pcm(out / name, 12289 if name.startswith("A") else 79653)
        samples = [v for v, in struct.iter_unpack("<f", data)]
        require(all(math.isfinite(x) for x in samples), label + " non-finite output")
        maximum = max(map(abs, samples))
        require((abs(maximum - 0.5) < 1e-6 if "Peak" in name else 0.1 < maximum < 0.4), label + " wrong peak")
        pcm[name] = data
    print("PASS", label, "installed", sorted(expected), "notifications", len(notices), "partial", partial, flush=True)
    return pcm


def file_tests(root, executable):
    # Reuse actual closed WAVs, with both pre-existing and absent targets.
    seed = root / "batch-direct/out"
    previous = root / "case/direct-insert-saved.wav"
    cases = dict(ok="committed calls=4", rollback="rolled back calls=7 cleanup=4",
                 recovery="manual recovery required calls=7 cleanup=3", truncated="changed WAV:",
                 changed="changed WAV:", incomplete="Incomplete WAV batch", readonly="Not a writable",
                 symlink="Not a writable", hardlink="Not a writable")
    for mode, reason in cases.items():
        case = root / ("file-" + mode)
        stage = case / "stage"
        shutil.copytree(seed, stage)
        (case / ".d9-synthetic").touch()
        original = {}
        staged = {}
        for file in sorted(stage.iterdir()):
            dest = case / file.name
            staged[dest] = identity(file)
            if "Raw" in file.name:
                original[dest] = identity(shutil.copyfile(previous, dest))
        a = case / "A_Raw.wav"
        b = case / "B_Raw.wav"
        if mode == "truncated":
            with (stage / "B_Peak.wav").open("r+b") as f:
                f.truncate(f.seek(0, 2) - 8)
        elif mode == "changed":
            original[a] = identity(shutil.copyfile(seed / "A_Peak.wav", case / "external.wav"))
        elif mode == "readonly":
            a.chmod(0o400)
        elif mode == "symlink":
            (case / "A_Peak.wav").symlink_to(a)
        elif mode == "hardlink":
            (case / "A_Peak.wav").hardlink_to(a)
        proc = subprocess.run([executable, mode], env={"LC_ALL": "C", "HOME": str(case)}, cwd=case,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=5)
        log = proc.stdout
        require(proc.returncode == int(mode != "ok") and reason in log, mode, log)
        if mode not in ("ok", "rollback", "recovery"):
            require("calls=0" in log, mode + " changed paths before preflight", log)
        # Exchange changes ctime even when rolled back. Check device, inode,
        # mtime and bytes for every original and every staged output.
        def same(path, stamp):
            now = identity(path)
            return now[:2] == stamp[:2] and now[3:] == stamp[3:]

        for target, new in staged.items():
            source = stage / target.name
            if mode == "ok" or (mode == "recovery" and target == b):
                require(same(target, new), mode + " wrong result")
                if target in original:
                    require(same(source, original[target]), mode + " missing old take")
                else:
                    require(not source.exists(), mode)
            elif target in original:
                require(same(target, original[target]), mode + " failed to preserve original")
            elif target.name == "A_Peak.wav" and mode in ("symlink", "hardlink"):
                require(target.samefile(a) and target.is_symlink() == (mode == "symlink"), mode)
            else:
                require(not target.exists() and not target.is_symlink(), mode + " unexpected new file")
            if mode == "rollback":
                require(same(source, new), mode + " rollback failed")
        if mode == "recovery":
            require(f"staged={stage / b.name} target={b}" in log, "No recovery coordinates", log)
        print("PASS file", mode, log.strip().splitlines()[-1], flush=True)


def exercise(root, box, build):
    reference = trial(root, box, build, "legacy-good", "direct")
    for name, pcm in sorted(reference.items()):
        print(name, hashlib.sha256(pcm).hexdigest(), flush=True)
    for mode, kind in (("batch", "direct"), ("batch", "isolated"), ("absent", "isolated")):
        require(trial(root, box, build, mode, kind) == reference, mode + " PCM mismatch")
    for mode, kind in (("late", "crash"), ("short", "direct"), ("single-blocked", "direct")):
        damaged = trial(root, box, build, "legacy-" + mode, kind)
        require(all(pcm == reference[name] for name, pcm in damaged.items()), mode + " wrong legacy control")
        trial(root, box, build, mode, kind)
    trial(root, box, build, "late-absent", "crash")
    trial(root, box, build, "duplicate", "direct")
    trial(root, box, build, "unsupported", "direct")
    file_tests(root, build / "file-tests")


def compile_tests(build):
    subprocess.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-O0", "-g0",
                    HERE / "wav_batch_test.cc", "-Wl,--wrap=renameat2", "-lsndfile", "-o", build / "file-tests"],
                   cwd=build, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TMPDIR": build, "HOME": build}, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, required=True)
    parser.add_argument("--box", type=Path, required=True)
    args = parser.parse_args()
    tree, box = args.tree.resolve(strict=True), args.box
    bootstrap.package(box)
    with tempfile.TemporaryDirectory(prefix="d6-wavs-", dir="/tmp") as name:
        work = Path(name)
        stage(work, tree)
        core_probe.build(work, tree)
        compile_tests(work)
        root = work / "acceptance"
        peers = root / "peers"
        peers.mkdir(parents=True)
        index = bootstrap.install(root, box, {mode: peers / mode for mode in ("crash", "deadline", "bad-id")})
        session.exercise(root, box, index, peers, "ok")
        exercise(root, box, work)
        core_probe.exercise(root, box, tree, work, index)
        print("PASS D8 regression on the same core")
    print("PASS WAV batch acceptance including D8 partial-publication controls")
