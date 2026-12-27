# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the installed binaries and a disposable copy using libardour Dummy."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET


def rescue(kit, dest, env):
    """Cold extraction after a failed second channel. No host or device."""
    import struct
    import wave
    root = dest / "Тест записи"
    source = "interchange/Тест записи/audiofiles/left.wav"
    left = root / source
    left.parent.mkdir(parents=True)
    with wave.open(str(left), "wb") as w:
        w.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        w.writeframes(struct.pack("<hhh", -1, 16384, -8192))
    original = left.read_bytes()
    path = root / "failed-take-abcdef/capture.json"
    path.parent.mkdir()
    for partial in (True, False):
        item = dict(track="2", midi=False, path=source, paths=[source], start=98400, rate=48000, residual=1)
        if partial:
            item["paths"].append(source.replace("left.wav", "right.wav"))
        body = json.dumps(item)
        path.write_text(body)
        output = dest / ("partial" if partial else "complete")
        output.mkdir()
        r = subprocess.run([kit / "start.sh", "--recover-take", path, "--out", output],
                           cwd=dest, capture_output=True, env=env, timeout=15)
        if r.returncode < 0 or bool(r.returncode) != partial:
            raise SystemExit(f"Unexpected extraction outcome {r.returncode} {r.stderr!r}")
        receipt, = output.glob("recovered-*/report.json")
        data = json.loads(receipt.read_text())
        if data["saved"] != 1 or data["total"] != len(item["paths"]):
            raise SystemExit("Incorrect channel inventory")
        if partial and "error" not in data["channels"][1]:
            raise SystemExit("Failed partner not reported")
        raw = (receipt.parent / data["channels"][0]["output"]).read_bytes()
        stamp = struct.unpack_from("<Q", raw, raw.index(b"bext") + 8 + 338)[0]
        if stamp != 98400 or raw[raw.index(b"data") + 8:] != struct.pack("<ff", .5, -.25):
            raise SystemExit("Unexpected extracted timestamp or samples")
        if left.read_bytes() != original or path.read_text() != body:
            raise SystemExit("Extraction modified its inputs")
    print("PASS offline extraction, complete and partial · BWF position and PCM")


def check(kit):
    examples = kit / "examples"
    base = examples / "Base/Base.ardour"
    studio = ET.parse(examples / "Studio/Studio.ardour")
    names = {route.get("name") for route in studio.findall("Routes/Route")}
    if not {"Ника", "Ян", "Этюд", "Keys", "Комната", "Акценты"} <= names:
        raise SystemExit("Missing Studio tracks")
    music = examples / "Music/Music.ardour"
    song = ET.parse(music)
    outputs = song.findall('Routes/Route[@name="Octet"]/IO/Port[@direction="Output"][@type="audio"]/Connection')
    if len(outputs) != 16 or len(song.findall('Sources/Source[@type="midi"]')) != 6:
        raise SystemExit("Missing Octet outputs or MIDI clips")
    with tempfile.TemporaryDirectory() as temp:
        dest = Path(temp)
        env = dict(PATH="/usr/bin:/bin", HOME=temp, LC_ALL="C.UTF-8", XDG_RUNTIME_DIR=temp)

        def run(binary, *args):
            return subprocess.check_output([kit / "bin" / binary, *args], cwd=dest,
                                           env=env, timeout=90)

        version = (Path(__file__).resolve().parents[3] / "VERSION").read_text().strip()
        if run("daw-lab", "--version").decode().strip() != "Radour " + version:
            raise SystemExit("Unexpected Radour version")
        # A version query must also work on a fresh read-only install, without
        # creating exports/copies or invoking the desktop on the caller's profile.
        version_root = dest / "version-check"
        version_root.mkdir()
        (version_root / "bin").symlink_to((kit / "bin").resolve(), target_is_directory=True)
        version_script = version_root / "start.sh"
        version_script.write_bytes((kit / "start.sh").read_bytes())
        version_script.chmod(0o700)
        launched = subprocess.check_output([version_script, "--version"], env=env, cwd=dest, timeout=30)
        if launched.decode().strip() != "Radour " + version or set(version_root.iterdir()) != {
                version_root / "bin", version_script}:
            raise SystemExit("Launcher version query changed the installation or returned a wrong version")
        rescue(kit, dest, env)
        # Exercise the actual launcher. Offline commands cannot inherit the UI
        # defaults for --samples or --out, require JACK, or touch the XML.
        session = examples / "Studio/Studio.ardour"
        before = session.read_bytes()
        launcher = kit / "start.sh"
        catalog = json.loads(subprocess.check_output([launcher, "--list-playlists", session],
                                                     cwd=dest, env=env, timeout=30))
        track = next(t for t in catalog["tracks"] if t["name"] == "Ника")
        raw = dest / "playlist.wav"
        subprocess.run([launcher, "--render-playlist", session, track["id"], "--out", raw,
                        "--range", "108000", "172800"], cwd=dest, env=env, timeout=60, check=True)
        data = raw.read_bytes()
        start = data.index(b"data") + 8
        if session.read_bytes() != before or len(data) - start != 64800 * 4 or not any(data[start:]):
            raise SystemExit("Incorrect offline Studio playlist or changed project")
        print("PASS offline Rust playlist launch, range and WAV")
        def report(*cmd):
            return json.loads(subprocess.check_output([launcher, *cmd], cwd=dest, env=env, timeout=60))
        # The Base fixture has one unity stereo track connected directly to
        # the master. Both post-fader taps must agree, including on a seek.
        base_before = base.read_bytes()
        routes = report("--list-playlists", base)
        source, = routes["tracks"]
        master, = (r for r in routes["buses"] if r["master"])
        interval = ("--range", "5", "72005")
        strip = report("--analyze-strip", base, source["id"], *interval)
        mix = report("--analyze-mix", base, master["id"], *interval)
        if (strip["point"] != "strip" or strip["track"] != source["id"]
                or mix["point"] != "mix" or mix["bus"] != master["id"]
                or mix["start"] != 5 or mix["end"] != 72005 or mix["local_spline"]
                or mix["levels"] != strip["levels"] or mix["levels"]["channels"] != 2
                or mix["levels"]["frames"] != 72000 or mix["levels"]["integrated_lufs"] is None):
            raise SystemExit("Incorrect strip or master analysis")
        for tap, route in (("strip", source), ("mix", master)):
            output = dest / (tap + ".wav")
            result = report("--render-" + tap, base, route["id"], "--out", output, *interval,
                            "--bwf", "--normalize", "-23", "--ceiling", "-1")
            wav = output.read_bytes()
            if (result["point"] != tap or result["frames"] != 72000 or b"bext" not in wav
                    or len(wav) - wav.index(b"data") - 8 != 72000 * 2 * 4):
                raise SystemExit("Incorrect post-fader normalized BWF")
        if (dest / "strip.wav").read_bytes() != (dest / "mix.wav").read_bytes():
            raise SystemExit("Unity master differs from its single input")
        # Never pass off unprocessed material as the sound of the Studio chain.
        blocked = dest / "unsupported.wav"
        failure = subprocess.run([launcher, "--render-strip", session, track["id"], "--out", blocked],
                                 cwd=dest, env=env, timeout=60, capture_output=True)
        if (failure.returncode == 0 or b"lv2" not in failure.stderr.lower() or blocked.exists()
                or base.read_bytes() != base_before or session.read_bytes() != before):
            raise SystemExit("Unsafe post-fader render with an active plugin or changed session")
        print("PASS offline Rust strip, master, gain verification and rejection of active plugins")
        takes = report("--list-takes", session, track["id"])["regions"]
        levels = report("--analyze-playlist", session, track["id"], "--range", "108000", "172800")["levels"]
        if levels["frames"] != 64800 or levels["integrated_lufs"] is None:
            raise SystemExit("Incorrect playlist analysis")
        ab = dest / "audition.wav"
        first, second = takes[:2]
        pair = report("--compare-takes", session, first["id"], second["id"], "--fps", "60",
                      "--ceiling", "-1", "--out", ab)
        if (pair["plan"]["delta_samples"] != second["frames"] - first["frames"]
                or pair["verification"]["ceiling_met"] is not True
                or pair["audition"]["frames"] != first["frames"] + 24000 + second["frames"]
                or not ab.is_file() or session.read_bytes() != before):
            raise SystemExit("Invalid A/B comparison or changed source snapshot")
        print("PASS saved playlist loudness, isolated A/B audition and true peak recheck")
        profile = dest / "line.jsonl"
        summary = report("--analyze-playlist", session, track["id"], "--range", "108000", "172800",
                         "--profile", profile)
        points = [json.loads(row) for row in profile.read_text(encoding="utf-8").splitlines()]
        if (len(points) != 14 or points[0]["start"] != 108000 or points[-1]["end"] != 172800
                or not points[-1]["partial"] or any(a["end"] != b["start"] for a,b in zip(points,points[1:]))
                or summary["levels"] != levels):
            raise SystemExit("Incorrect 100 ms profile or changed measured level")
        normalized = dest / "Выдача.wav"
        checked = report("--render-playlist", session, track["id"], "--out", normalized,
                         "--range", "108000", "172800", "--normalize", "-23", "--ceiling", "-1",
                         "--format", "s24", "--bwf", "--tpdf-seed", "127")
        written = checked["normalization"]["encoded"]
        header = normalized.read_bytes()
        position = header.index(b"bext") + 8 + 338
        if (int.from_bytes(header[position:position+8], "little") != 108000
                or written["frames"] != 64800 or abs(written["integrated_lufs"]+23) > .01
                or written["true_peak_dbtp"] > -1 or checked["saturated_samples"] != 0):
            raise SystemExit("Wrong BWF time, normalized level, peak or length")
        print("PASS 14 time bins, encoded LUFS-I, true peak, 24-bit BWF timestamp and TPDF")
        delivery = dest / "Файлы для проверки"
        package = report("--encode-set", normalized, "--out", delivery, "--formats", "flac",
                         "--quality", "high")
        single, = package["outputs"]
        if (single["codec"] != "flac" or single["frames"] != written["frames"]
                or not single["lossless_verified"] or not package["directory_synced"]
                or not (delivery / "render.flac").is_file() or not (delivery / "report.tsv").is_file()
                or normalized.read_bytes() != header or session.read_bytes() != before):
            raise SystemExit("FLAC delivery failed or source modified")
        print("PASS packaged FLAC, verified exact samples, unchanged source and project")
        source = base.read_bytes()
        run("engine", kit / "host/dawlab-engine", base, dest)
        if base.read_bytes() != source or len(list(dest.glob("*/Base/Base.ardour"))) != 1:
            raise SystemExit("The copy was not created or the source changed")
        snapshot = run("engine", kit / "host/dawlab-engine", music, dest, "--verify")
        expected = {b"Strip " + r.attrib["name"].encode() for r in song.findall("Routes/Route")}
        if not expected.issubset(snapshot.splitlines()):
            raise SystemExit("Music did not load in libardour")
        run("daw-lab", "--backend", "silent", "--wav", examples / "Etude.wav",
            "--render", dest / "test.wav")
        probe = subprocess.check_output(
            ["ffprobe", "-v", "error", "-show_entries",
             "stream=codec_name,channels,sample_rate,duration_ts", "-of", "json", dest / "test.wav"],
            env=env, timeout=30)
        streams = json.loads(probe)["streams"]
        if streams != [{"codec_name": "pcm_s24le", "sample_rate": "48000",
                        "channels": 1, "duration_ts": 768000}]:
            raise SystemExit(f"Unexpected Etude render {streams}")
        if not json.loads(run("daw-control")):
            raise SystemExit("Empty control registry")
        info = json.loads(run("daw-video", examples / "Studio.mkv"))
        if info["seconds"] <= 0 or not info["video"]:
            raise SystemExit("FilmCraft could not import Studio.mkv")
    print("PASS Radour · Base / Studio / Music · libardour Dummy · WAV · command catalog · FilmCraft")


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(strict=True))
