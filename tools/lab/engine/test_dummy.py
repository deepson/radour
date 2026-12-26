# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a synthetic fixture and verify the Rust client, native host and stock export on Dummy."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
import test_pcm as pcm


def hashes(directory):
    return {p.relative_to(directory): hashlib.sha256(p.read_bytes()).digest()
            for p in directory.rglob("*") if p.is_file()}


def assert_copy(seed, session):
    before = ET.parse(seed / "Base.ardour")
    after = ET.parse(session / "Base.ardour")
    name = 'Routes/Route[@name="Анна А"]'
    gain = 'Processor[@type="amp"]/Controllable[@name="gaincontrol"]'
    assert before.find(name).get("id") == after.find(name).get("id")
    assert before.find(name).find(gain).get("value") == "1"
    assert after.find(name).find(gain).get("value") == "0.5"
    assert after.find('Routes/Route[@name="Master"]').find(gain).get("value") == "1"
    assert after.find('Config/Option[@name="auto-play"]').get("value") == "1"
    for path in ["Extra/DAWLabSubtitles", "Extra/DAWLabSubtitles/Track", "Extra/DAWLabSubtitles/Chunk"]:
        a, b = before.find(path), after.find(path)
        assert a.attrib == b.attrib and (a.text or "").strip() == (b.text or "").strip()
    for folder in [seed, session]:
        history = ET.parse(folder / "Base.history")
        assert history.find("UndoTransaction/DAWLabSubtitleCommand").get("expected") == "rev-new"
    assert hashes(seed / "interchange") == hashes(session / "interchange")
    assert not list(session.glob("*.pending")) and not list(session.glob("*.reclog"))
    assert not any(n.get("value") != "0" for n in after.findall('.//Controllable[@name="rec-enable"]'))


def wire(host, file, error=None, offline=False):
    """Use raw frames so the Rust type system cannot hide host validation bugs."""
    with subprocess.Popen([host, file], env={}, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        try:
            token = ""

            def call(seq, op, *args, expected=None, revision=0):
                request = [1, seq, token, revision, op, *args]
                child.stdin.write(json.dumps(request).encode() + b"\n")
                child.stdin.flush()
                if not select.select([child.stdout], [], [], 10)[0]:
                    raise TimeoutError(op)
                reply = json.loads(child.stdout.readline())
                assert reply["id"] == seq and reply["v"] == 1 and reply.get("error") == expected, reply
                return reply

            token = call(0, "hello")["version"]["instance"]
            if offline:
                call(1, "session.open_offline")
                call(2, "transport.play", expected="offline")
                assert not call(3, "transport.status")["result"]["rolling"]
                assert call(4, "transport.seek", 441)["result"]["sample"] == 441
                call(5, "session.close")
                assert child.wait(timeout=10) == 0
                return
            call(1, "session.open", expected=error)
            if error is None:
                call(2, "transport.record", expected="unknown_op")
                call(3, "transport.seek", 2**64 - 1, expected="invalid")
                call(4, "transport.seek", 0.5, expected="invalid")
                call(5, "transport.play", True, expected="invalid")
                call(6, "session.save", "/arbitrary", expected="invalid")
                assert not call(7, "transport.seek", 441)["result"]["rolling"]
                call(7, "transport.play", expected="sequence")
                status = call(8, "transport.status")["result"]
                assert status["stopped"] and not status["record_enabled"] and status["sample"] == 441
                call(9, "transport.play")
                call(10, "transport.stop", revision=100)
                assert not status["auto_play"]
                track = call(11, "session.snapshot")["result"]["tracks"][0]
                assert not track["writable"]
                call(12, "mixer.gain", track["id"], 0.25, expected="protected_gain")
                # Simulate another writer which does not participate in advisory locking.
                pending = file.with_suffix(".pending")
                pending.write_bytes(b"recovery")
                call(13, "session.save", expected="recovery_required")
                assert pending.read_bytes() == b"recovery"
                pending.rename(file.parent / "recovery-kept")
                history = file.with_suffix(".history")
                original_history = history.read_bytes()
                history.write_bytes(b"<UndoHistory/>")
                call(14, "session.save", expected="unsupported_history")
                assert history.read_bytes() == b"<UndoHistory/>"
                history.write_bytes(original_history)
                other = file.read_bytes() + b"\n"
                replacement = file.with_suffix(".other")
                replacement.write_bytes(other)
                replacement.replace(file)
                call(15, "session.save", expected="changed_on_disk")
                assert file.read_bytes() == other
                call(16, "session.close")
            assert child.wait(timeout=10) == (1 if error else 0)
        finally:
            if child.poll() is None:
                child.kill()


def check_rejections(work, seed, host):
    session = work / "protocol" / "Base"
    shutil.copytree(seed, session)
    file = session / "Base.ardour"
    bad = subprocess.run([host, file], env={}, input=b'[2,0,"",0,"hello"]\n', capture_output=True, timeout=5)
    assert bad.returncode == 1 and json.loads(bad.stdout)["error"] == "incompatible"
    wire(host, file, "copy_required")
    (session / ".dawlab-copy-v1").write_text(file.name)
    original = file.read_bytes()
    bare = file.with_suffix("")
    bare.write_bytes(original)
    wire(host, file, "ambiguous_path")
    bare.rename(session / "unused-state")
    tree = ET.fromstring(original)
    ET.SubElement(tree, "UnknownState")
    file.write_bytes(ET.tostring(tree, encoding="utf-8", xml_declaration=True))
    wire(host, file, "unsupported_state")
    for xpath, key, value, error in [
        ('.//Controllable[@name="rec-enable"]', "value", "1", "record_armed"),
        ('Config/Option[@name="external-sync"]', "value", "1", "external_sync"),
        ('Sources/Source', "name", "../Signal.wav", "external_media"),
        ('Sources/Source', "name", "lost.wav", "missing_media"),
        ('ControlProtocols/Protocol', "active", "1", "control_surface"),
        ('.//AutomationList[@automation-id="gain"]', "state", "Write", "automation_write"),
        ('Routes/Route/Processor', "type", "lv2", "unsupported_processor"),
        ('Script', None, "YQ==", "session_script"),
    ]:
        tree = ET.fromstring(original)
        if key:
            tree.find(xpath).set(key, value)
        else:
            tree.find(xpath).text = value
        modified = ET.tostring(tree, encoding="utf-8", xml_declaration=True)
        file.write_bytes(modified)
        wire(host, file, error)
        assert file.read_bytes() == modified
    tree = ET.fromstring(original)
    tree.find('Config/Option[@name="auto-play"]').set("value", "0")
    tree.find('Routes/Route[@name="Анна А"]//AutomationList[@automation-id="gain"]').set("state", "Play")
    file.write_bytes(ET.tostring(tree, encoding="utf-8", xml_declaration=True))
    wire(host, file, offline=True)
    wire(host, file)
    print("PASS offline clock, protocol, record arm, autoplay off, sync, scripts, surfaces, automation, media", flush=True)


def check(work, args):
    host = args.host
    if not host:
        host = work / "host/dawlab-engine"
        subprocess.run([sys.executable, "-B", HERE / "build.py", host.parent, "--tree", args.tree], check=True)
    host = host.resolve(strict=True)
    expected = pcm.reference_audio()
    seed = pcm.seed_session(work, args.studio_bin.resolve(), expected["24"])
    # Rename both the route and its ports. Source metadata includes a UTF-8 subtitle.
    xml = pcm.variant(seed, "1", True).decode().replace("Anna", "Анна А")
    tree = ET.fromstring(xml)
    tree.find('Config/Option[@name="auto-play"]').set("value", "1")
    tree.find('Extra/DAWLabSubtitles').set("revision", "rev-new")
    (seed / "Base.history").write_text(
        '<UndoHistory><UndoTransaction timestamp="2026-12-17T00:00:00.000000Z" name="Смена роли">'
        '<DAWLabSubtitleCommand version="1" expected="rev-new" settings-only="1">'
        '<DAWLabSubtitles version="1" revision="rev-old" source="test.ass" pattern="Анна"/>'
        '</DAWLabSubtitleCommand></UndoTransaction></UndoHistory>', encoding="utf-8")
    (seed / "Base.ardour").write_bytes(ET.tostring(tree, encoding="utf-8", xml_declaration=True))
    original = hashes(seed)
    (work / "copies").mkdir()
    env = dict(os.environ, LAB_ENGINE=str(host), LAB_FIXTURE=str(work),
               CARGO_NET_OFFLINE="true", CARGO_BUILD_JOBS="1")
    env.setdefault("CARGO_TARGET_DIR", str(work / "target"))
    subprocess.run(["cargo", "test", "--manifest-path", ROOT / "rust-daw/Cargo.toml",
                    "--offline", "--locked", "-j1", "-p", "daw-control", "--test", "dummy",
                    "--", "--ignored", "--nocapture"], env=env, check=True, timeout=180)
    session, = (work / "copies").glob("*/Base")
    assert_copy(seed, session)
    # Stock Ardour gets a separate replica, so its load cannot affect the saved state under test.
    exported = work / "stock/Base"
    shutil.copytree(session, exported)
    wav = work / "result.wav"
    pcm.run(work / "export-profile", args.reference_bin.resolve() / "ardour9-export",
            "-s", str(pcm.RATE), "-b", "float", "-o", wav, exported, "Base")
    payload = pcm.payload(wav, "float")
    assert payload == expected["float"]
    print(f"PASS stock export {pcm.FRAMES} stereo frames Float32, SHA-256 {hashlib.sha256(payload).hexdigest()}",
          flush=True)
    check_rejections(work, seed, host)
    assert hashes(seed) == original
    print("PASS source intact, no captured media, track ID, master gain and embedded ASS preserved")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to keep test assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, default=ROOT)
    parser.add_argument("--host", type=Path, help="already built dawlab-engine")
    parser.add_argument("--studio-bin", type=Path, default=pcm.STUDIO_BIN)
    parser.add_argument("--reference-bin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--keep-under", type=Path, help="retain the new synthetic session for the example")
    args = parser.parse_args()
    if args.keep_under:
        work = Path(tempfile.mkdtemp(prefix="lab-engine-test-", dir=args.keep_under.resolve(strict=True)))
        print(f"Fixture {work}", flush=True)
        check(work, args)
        track = ET.parse(work / "Base/Base.ardour").find('Routes/Route[@name="Анна А"]')
        print(f'Track ID {track.get("id")}')
    else:
        with tempfile.TemporaryDirectory(prefix="lab-engine-test-") as tmp:
            check(Path(tmp), args)
