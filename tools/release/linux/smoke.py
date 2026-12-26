# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the installed binaries and a disposable copy using libardour Dummy."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET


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
