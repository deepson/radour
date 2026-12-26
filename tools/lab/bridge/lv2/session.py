# SPDX-License-Identifier: GPL-3.0-or-later
"""One controlled session, two independent LV2 paths, real candidate-40 CLI."""
import hashlib
import math
import os
from pathlib import Path
import re
import shutil
import signal
import struct
import subprocess
import sys
import time
import xml.etree.ElementTree as ET

import check
import strict

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import test_export as d6

# Keep discovery helpers, desktop, other backends and all other bundles
# outside the namespace. Only files covered by the pinned index are bound.
RUNTIME = """
luasession utils/dawlab9-export
libardourcp.so libardour.so.3 libmidipp.so.4 libevoral.so.0 libtemporal.so.0
libaudiographer.so.0 libptformat.so.0 libpbd.so.4 libsuil.so.0
backends/libdummy_audiobackend.so
panners/libpan1in2out.so panners/libpan2in2out.so panners/libpanbalance.so panners/libpanvbap.so
""".split()


def runtime(box, index):
    cmd = []
    for name in RUNTIME:
        key = f"lib/ardour9/{name}"
        path = (box / key).resolve(strict=True)
        if not path.is_relative_to(box) or hashlib.sha256(path.read_bytes()).hexdigest() != index[key]:
            raise RuntimeError(f"Unverified runtime file: {name}")
        cmd.extend(["--ro-bind", path, f"/pkg/{name}"])
    return cmd


def sandbox(work, binds, label, lv2):
    profile = work / "profiles" / label
    profile.mkdir(mode=0o700, parents=True)
    env = dict(PATH="/usr/bin:/bin", LC_ALL="C", TZ="UTC", LD_LIBRARY_PATH="/pkg",
               ARDOUR_BACKEND_PATH="/pkg/backends", ARDOUR_PANNER_PATH="/pkg/panners",
               ARDOUR_NO_PATCHFILES="1", LV2_PATH="/lv2", TMPDIR="/tmp")
    for var in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        env[var] = "/case/profiles/" + label
    for var in ("ARDOUR_CONFIG_PATH", "ARDOUR_DATA_PATH", "ARDOUR_DLL_PATH", "LADSPA_PATH",
                "LADSPA_RDF_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH", "VAMP_PATH"):
        env[var] = "/case/empty"
    cmd = ["unshare", "--user", "--map-root-user", "--net", "bwrap", "--unshare-pid",
           "--unshare-ipc", "--die-with-parent", "--clearenv", "--ro-bind", "/usr/lib", "/usr/lib",
           "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
           *binds, "--ro-bind", lv2, "/lv2", "--ro-bind", HERE / "session.lua", "/session.lua",
           "--bind", work, "/case", "--chdir", "/case"]
    for name in ("ladspa", "vst3", "vst", "lv2", "lxvst", "linux_vst"):
        path = Path("/usr/lib") / name
        if path.exists():
            cmd.extend(["--ro-bind", work / "empty", path])
    for key, value in env.items():
        cmd.extend(["--setenv", key, value])
    return cmd


def children(pid):
    result = set()
    for path in Path(f"/proc/{pid}/task").glob("*/children"):
        try:
            result.update(map(int, path.read_text().split()))
        except FileNotFoundError:
            pass
    return result


def kill_worker(process, work):
    # Only the single sidecar child of luasession in its own PID
    # namespace is eligible. Signal the checked pidfd, never a numeric PID.
    deadline = time.monotonic() + 10
    while not (work / "rolling").exists():
        if process.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError("No crash handshake from Lua")
        time.sleep(0.005)

    def locate(pid):
        for child in children(pid):
            argv = Path(f"/proc/{child}/cmdline").read_bytes().split(b"\0")
            if argv[0] == b"/pkg/luasession":
                for worker in children(child):
                    yield child, worker
            else:
                yield from locate(child)

    (parent, worker), = locate(process.pid)
    fd = os.pidfd_open(worker)
    try:
        status = Path(f"/proc/{parent}/status").read_text()
        namespace_ids = re.search(r"^NSpid:(.*)$", status, re.M)[1].split()
        args = Path(f"/proc/{worker}/cmdline").read_bytes().split(b"\0")
        if (len(namespace_ids) < 2 or
                args != [b"/lv2/isolated.lv2/bridge-host", namespace_ids[-1].encode(), b""] or
                list(locate(process.pid)) != [(parent, worker)] or process.poll() is not None):
            raise RuntimeError("Unexpected session worker")
        signal.pidfd_send_signal(fd, signal.SIGKILL)
        print("SIGKILL sent to the isolated session worker via pidfd", flush=True)
    finally:
        os.close(fd)


def run(work, binds, label, lv2, *args):
    cmd = sandbox(work, binds, label, lv2)
    path = work / (label + ".log")
    with path.open("xb") as out:
        with subprocess.Popen([*cmd, *args], cwd=work, stdout=out, stderr=subprocess.STDOUT,
                              env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"}) as result:
            try:
                if label == "isolated-crash":
                    kill_worker(result, work)
                result.wait(timeout=30)
            except BaseException:
                if result.poll() is None:
                    result.kill()
                raise
    log = path.read_text(errors="replace")
    if result.returncode:
        raise RuntimeError(f"{label} exited with {result.returncode}\n{log}")
    return log


def saved(path, mode, kind):
    xml = ET.parse(path)
    plugin, = xml.findall('Routes/Route/Processor[@type="lv2"]')
    isolated = kind == "isolated"
    uri = "urn:dawlab:ace-isolated-stereo" if isolated else "urn:ardour:a-comp#stereo"
    if (plugin is not xml.find('Routes/Route[@name="Voice FX"]/Processor[@type="lv2"]') or
            (plugin.get("unique-id"), plugin.get("active"), plugin.get("count"),
             plugin.get("use-user-latency")) != (uri, "1", "1", "0")):
        raise RuntimeError(f"Unexpected insert in {path}")
    for port in ("InputMap-0", "OutputMap-0"):
        mapping = [(m.get("type"), m.get("from"), m.get("to")) for m in plugin.find(port)]
        if mapping != [("audio", "0", "0"), ("audio", "1", "1")]:
            raise RuntimeError(f"Unexpected stereo or sidechain routing: {mapping}")
    controls = {p.get("symbol"): float(p.get("value")) for p in plugin.findall("lv2/Port")}
    values = (8.5, 195, 1.5, 4.5, -21.75, 0) if mode in ("insert", "bypass") else (2, 60, 2, 9, -32, 0)
    expected = dict(zip(("att", "rel", "kn", "rat", "thr", "mak"), values))
    expected.update(sidech=0, enable=int(mode != "bypass"))
    if isolated:
        expected.update(restart=0, freewheel=0)
    if controls != expected:
        raise RuntimeError(f"Bad saved controls in {path}: {controls}")


def equal(label, actual, expected):
    if actual != expected:
        pos = next((i for i, (x, y) in enumerate(zip(actual, expected)) if x != y), min(len(actual), len(expected)))
        raise RuntimeError(f"{label}: first different stereo frame {pos // 8}")


def mono(path):
    # Ardour records each side of the internal print as WAVE_EXTENSIBLE.
    raw = path.read_bytes()
    if struct.unpack_from("<4sI4s", raw) != (b"RIFF", len(raw) - 8, b"WAVE"):
        raise ValueError(f"{path} invalid RIFF")
    pos, chunks = 12, {}
    while pos < len(raw):
        name, size = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        if pos + size > len(raw) or name in chunks:
            raise ValueError(f"{path} invalid chunk {name}")
        chunks[name] = raw[pos:pos + size]
        pos += size + size % 2
    fmt = chunks[b"fmt "]
    if (struct.unpack_from("<HHIIHH", fmt) != (65534, 1, 48000, 192000, 4, 32) or
            fmt[24:40] != bytes.fromhex("0300000000001000800000aa00389b71")):
        raise ValueError(f"{path} expected 48 kHz mono float32")
    data = chunks[b"data"]
    if not all(math.isfinite(x) and abs(x) <= 1 for x, in struct.iter_unpack("<f", data)):
        raise ValueError(f"{path} invalid capture levels")
    return data


def capture(work, log, wet, dry):
    # Positions from the actual transport, never search for an aligning
    # offset. Check both channels in the recorded Master during the fault.
    start, lost, resumed = (int(re.search(rf"D6 {name} (\d+)", log)[1])
                            for name in ("live 1024", "after kill", "restart"))
    audio = work / "Voice/interchange/Voice/audiofiles"
    left, right = (mono(audio / f"Print-1%{c}.wav") for c in "LR")
    if (len(left) != len(right) or start < 12000 or lost - start < 6144 or
            resumed - lost < 12288 or not resumed <= len(left) // 4 <= d6.FRAMES):
        raise RuntimeError(f"Unexpected capture extents: {start}, {lost}, {resumed}, {len(left) // 4}")
    live = b"".join(x[i:i+4] for i in range(0, len(left), 4) for x in (left, right))
    for label, lo, hi, reference in (("live ACE", 0, start, wet), ("failed dry", lost - 6144, lost, dry),
                                      ("recovered ACE", resumed - 4096, resumed, wet)):
        equal(label, live[lo*8:hi*8], reference[lo*8:hi*8])
        print(f"PASS Master {label} [{lo}, {hi}) unshifted stereo")
    # Cold restart is not a continuation of the pre-fault detector.
    changed = sum(live[i:i+8] not in (wet[i:i+8], dry[i:i+8]) for i in range(lost*8, resumed*8, 8))
    if changed == 0:
        raise RuntimeError("No cold detector transition in the capture")
    print(f"Observed {changed} transition frames after restart", flush=True)


def exercise(root, box, index, peers, single=None):
    work = root / "case"
    (work / "empty").mkdir(parents=True)
    (work / ".d6-dummy").touch(exist_ok=False)
    binds = runtime(box, index)
    direct = root / "reference/a-comp.lv2"
    direct.mkdir(parents=True)
    for name, data in check.pinned(box / "lib/ardour9/LV2").items():
        (direct / name).write_bytes(data)
    paths = {"direct": direct.parent, "isolated": root / "lv2", "plain": work / "empty"}
    # A separate broken copy tests the exporter's behavior when the worker
    # cannot start. Never rename/remove the installed executable.
    paths["missing"] = root / "missing"
    shutil.copytree(root / "lv2", paths["missing"], ignore=shutil.ignore_patterns("bridge-host"))

    def lua(mode, snapshot, kind):
        log = run(work, binds, f"{kind}-{mode}", paths[kind], "/pkg/luasession",
                  "/session.lua", mode, snapshot, kind)
        if f"D6 saved {mode} {snapshot}" not in log:
            raise RuntimeError(log)
        print(*(s for s in log.splitlines() if "D6 " in s), sep="\n", flush=True)
        return log

    def read_pcm(path):
        return d6.pcm(path, d6.FRAMES)

    def cli(label, snapshot, modules, path, extra=()):
        return run(work, binds + list(extra), label, modules, "/pkg/utils/dawlab9-export",
                   "-s", "48000", "-b", "float", "-o", f"/case/{path.relative_to(work)}",
                   "/case/Voice", snapshot)

    def direct_render(snapshot, kind):
        path = work / (snapshot + ".wav")
        cli(snapshot, snapshot, paths[kind], path)
        pcm = read_pcm(path)
        print(snapshot, hashlib.sha256(pcm).hexdigest(), flush=True)
        return pcm

    def controlled(snapshot, expected, scenario="ok", observe=None):
        modules = paths["isolated"] if scenario == "ok" else (
            paths["missing"] if scenario == "missing" else peers / scenario)
        name = snapshot if scenario == "ok" else "reject-" + scenario

        def invoke(token, pending):
            log = cli(name, snapshot, modules, pending, ("--setenv", "D6_ACE_EXPORT_TOKEN", token))
            if original != wav.read_bytes():
                raise RuntimeError("Input WAV changed before publication")
            if observe is not None:
                observe(read_pcm(pending))
            return log

        return strict.publish(work, name, invoke, read_pcm, expected)

    lua("create", "Voice", "plain")
    audio = d6.reference_audio()
    baseline, _, wav = d6.attach(work, audio["24"])
    original = wav.read_bytes()
    dry = b"".join(struct.pack("<f", x * 1.5) for x, in struct.iter_unpack("<f", audio["float"]))
    if single is None:
        equal("plain", direct_render("Voice", "plain"), dry)
        strict.negative_checks(work)
    reference = {"bypass": dry}
    for kind in ("direct", "isolated"):
        previous = baseline
        for mode in ("insert", "bypass", "edit", "crash"):
            if (mode == "crash" and kind == "direct") or (single and mode != "insert"):
                break
            snapshot = f"{kind}-{mode}-saved"
            previous = shutil.copyfile(previous, baseline.with_name(snapshot + ".ardour"))
            log = lua(mode, snapshot, kind)
            saved(previous, mode, kind)
            if kind == "direct":
                actual = direct_render(snapshot, kind)
            else:
                expected = reference["edit" if mode == "crash" else mode]
                actual = controlled(snapshot, expected, single or "ok")
            if kind == "direct" and mode != "bypass":
                if actual in reference.values() or not all(math.isfinite(v) for v, in struct.iter_unpack("<f", actual)):
                    raise RuntimeError("ACE settings did not produce distinct finite PCM")
                reference[mode] = actual
            else:
                equal(snapshot, actual, reference["edit" if mode == "crash" else mode])
            if mode == "crash":
                capture(work, log, reference["edit"], dry)
    if single:
        if original != wav.read_bytes():
            raise RuntimeError("Input WAV changed")
        return

    failed = shutil.copyfile(baseline.with_name("isolated-edit-saved.ardour"),
                             baseline.with_name("NoWorker.ardour"))
    lua("missing", failed.stem, "missing")
    saved(failed, "edit", "isolated")
    for mode, code in zip(strict.FAULTS, (5, 2, 3, 4), strict=True):
        absent = mode == "missing"
        snapshot = failed.stem if absent else "isolated-edit-saved"
        seen = []
        try:
            controlled(snapshot, reference["edit"], mode, seen.append)
        except strict.Rejected as exc:
            r = exc.report
            if (r is None or r.reason != code or (r.blocks, r.frames) != strict.COVERAGE or
                    (r.first_block, r.first_frame, r.first_size) != ((1, 0, 1024) if absent else (137, 137216, 1024)) or
                    r.confirmed != r.first_block - 1 or r.confirmed_frames != r.first_frame or
                    (r.packet == 0) != absent):
                raise
            print(f"PASS rejected {mode}: {exc}")
        else:
            raise RuntimeError(f"Published {mode}")
        if (root / "published" / f"reject-{mode}.wav").exists() or any(work.glob(".pending-*")):
            raise RuntimeError("Failed export leaked a file")
        # Inspect the CLI's actual (discarded) result. The failed block
        # follows preroll; the file changes from real ACE to dry at 39184.
        split = 0 if absent else 39184 * 8
        rejected, = seen
        equal(mode, rejected, reference["edit"][:split] + dry[split:])
    print("PASS four refused exports, wet to dry at WAV frame 39184 for mid-render faults, no partial WAV published")
    if original != wav.read_bytes():
        raise RuntimeError("Input WAV changed")
    print(f"PASS Dummy ACE {d6.FRAMES} stereo frames, two settings, bypass, PDC, crash and reload")
