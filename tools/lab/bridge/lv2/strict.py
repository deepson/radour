# SPDX-License-Identifier: GPL-3.0-or-later
"""Publication gate for one candidate-40 Dummy render and one ACE instance."""
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import re
import secrets
import tempfile

REASONS = ("ok", "starting", "disconnected", "timeout", "bad-reply", "start-failed",
           "queue-full", "prior-dry")
FAULTS = ("missing", "crash", "deadline", "bad-id")
# Pinned session, including Ardour's silent preroll, split cycles and tail.
# These are freewheel inputs, distinct from the 96037 stereo output frames.
COVERAGE = (198, 200704)


@dataclass(frozen=True)
class Report:
    blocks: int
    frames: int
    confirmed: int
    confirmed_frames: int
    first_block: int
    first_frame: int
    packet: int
    first_size: int
    reason: int


class Rejected(RuntimeError):
    def __init__(self, message, report=None):
        super().__init__(message)
        self.report = report


def verify(log, token):
    records = [line for line in log.splitlines() if "D6_ACE_" in line]
    if len(records) != 1 or not re.fullmatch(r"D6_ACE_V1 " + re.escape(token) + r"( [0-9]{1,20}){9}", records[0]):
        raise Rejected("Missing, duplicate, stale or malformed ACE report")
    fields = list(map(int, records[0].split()[2:]))
    r = Report(*fields)
    if max(fields) >= 1 << 64 or r.reason >= len(REASONS):
        raise Rejected("Invalid ACE report values")
    if r.reason:
        raise Rejected(f"{REASONS[r.reason]} block={r.first_block} frame={r.first_frame} "
                       f"size={r.first_size} packet={r.packet} confirmed={r.confirmed}/{r.blocks}", r)
    if (r.blocks, r.frames) != COVERAGE or (r.confirmed, r.confirmed_frames) != COVERAGE or any(fields[4:]):
        raise Rejected("Incomplete or inconsistent ACE acknowledgement")
    return r


def publish(work, name, invoke, read_pcm, reference):
    """Only the gate sees the destination. Invoke must check process exit."""
    target = work.parent / "published" / (name + ".wav")
    token = secrets.token_hex(16)
    with tempfile.TemporaryDirectory(dir=work, prefix=".pending-") as directory:
        pending = Path(directory) / "render.wav"
        log = invoke(token, pending)
        report = verify(log, token)
        if pending.is_symlink() or not pending.is_file():
            raise Rejected("Missing regular WAV")
        pcm = read_pcm(pending)
        if pcm != reference:
            raise Rejected("WAV differs from the direct ACE reference")
        target.parent.mkdir(exist_ok=True)
        # Atomic, same filesystem, no overwrite. TemporaryDirectory unlinks
        # only our scratch name on success, validation failure or exception.
        os.link(pending, target, follow_symlinks=False)
    print(f"PASS published {target.name} {report.blocks} blocks {report.frames} freewheel frames "
          f"PCM {hashlib.sha256(pcm).hexdigest()}", flush=True)
    return pcm


def negative_checks(work):
    """Exercise fail-closed paths even if the PCM itself would match."""
    def attempt(name, change, content=b"reference"):
        def invoke(token, pending):
            pending.write_bytes(content)
            return change(f"D6_ACE_V1 {token} 198 200704 198 200704 0 0 0 0 0")

        try:
            publish(work, name, invoke, Path.read_bytes, b"reference")
        except Rejected:
            if (work.parent / "published" / (name + ".wav")).exists():
                raise RuntimeError(f"Unexpected publication after {name}")
            return
        raise RuntimeError(f"Invalid export accepted: {name}")

    attempt("no-report", lambda line: "")
    attempt("duplicate", lambda line: line + "\n" + line)
    attempt("stale", lambda line: line[:10] + ("0" if line[10] != "0" else "1") + line[11:])
    attempt("truncated", lambda line: line[:-2])
    attempt("short", lambda line: line.replace("200704", "200703"))
    attempt("missing-ack", lambda line: line.replace("198 200704 0", "197 200704 0"))
    attempt("false-ok", lambda line: line[:-9] + "1 0 0 0 0")
    attempt("failed-with-identical-pcm", lambda line: line[:-9] + "1 0 1 1024 3")
    attempt("bad-wav", lambda line: line, b"wrong")
    print("PASS missing, duplicate, stale, truncated, short, unconfirmed, inconsistent and wrong PCM")

    with tempfile.TemporaryDirectory(dir=work) as directory:
        root = Path(directory)
        (root / "case").mkdir()
        (root / "published").mkdir()
        previous = root / "published/keep.wav"
        previous.write_bytes(b"old")

        def collision(token, pending):
            pending.write_bytes(b"new")
            return f"D6_ACE_V1 {token} 198 200704 198 200704 0 0 0 0 0"

        try:
            publish(root / "case", "keep", collision, Path.read_bytes, b"new")
        except FileExistsError:
            if previous.read_bytes() != b"old" or any((root / "case").iterdir()):
                raise RuntimeError("Collision corrupted existing output or left scratch data")
        else:
            raise RuntimeError("Replaced previous output")
        print("PASS previous destination survived a name collision")
