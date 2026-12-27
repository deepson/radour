# SPDX-License-Identifier: GPL-3.0-or-later
"""VIDEO-04. Distinguishable frame and PCM sections either side of every cut."""
import os
import subprocess as sp


def generate(root):
    for name, colors, tones in (("A", ("red", "green"), (400, 600)),
                                ("B", ("blue", "yellow"), (800, 1000))):
        args = []
        for color, hz in zip(colors, tones):
            args.extend(["-f", "lavfi", "-i", f"color={color}:s=480x270:r=25:d=1",
                         "-f", "lavfi", "-i", f"sine=f={hz}:r=48000:d=1"])
        sp.run(["ffmpeg", "-nostdin", "-loglevel", "error", *args, "-filter_complex",
                "[0:v][1:a][2:v][3:a]concat=n=2:v=1:a=1[v][a]", "-map", "[v]", "-map", "[a]",
                "-c:v", "libx264", "-g", "25", "-c:a", "aac", "-b:a", "192k", root / (name+".mp4")], check=True)
    (root/"A.ass").write_text("""[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:02.00,Default,Анна,0,0,0,,Фрагмент А
""")
    (root/"B.srt").write_text("1\n00:00:00,000 --> 00:00:02,000\nФрагмент Б\n")


def verify(tree, binary, root):
    import array
    import json
    import math
    import xml.etree.ElementTree as ET
    # The second montage and both reopen checks also create fresh snapshots.
    # Never choose a different cut based on its filesystem timestamp.
    sessions = set((root/"exports").glob("dawlab-*/Base/Base.ardour"))
    session = root/"exports"/(root/"verify-session.txt").read_text()
    assert session in sessions and len(sessions) == 5, sessions
    key = ET.parse(session).find("Extra/DAWLabFilm").get("key")
    doc = session.with_name(f"DAWLab-Video-{key}.fcproj")
    target = root/"Final.mp4"
    cmd = [tree/"run.sh", "--video-export", session, target]
    env = dict(os.environ, RADOUR_GPUI=str(binary.parent.parent))
    sp.run(cmd, check=True, timeout=100, env=env)
    assert sp.run(cmd, stderr=-1, timeout=100, env=env).returncode != 0
    original = doc.read_bytes()
    try:
        # Only touch the generated private fixture.
        doc.write_bytes(original+b" ")
        rejected = root/"mismatch.mp4"
        attempt = sp.run([*cmd[:-1], rejected], capture_output=True, timeout=100, env=env)
        assert attempt.returncode and not rejected.exists() and b"FilmCraft" in attempt.stderr
    finally:
        doc.write_bytes(original)
    def ff(*args):
        return sp.check_output(["ffmpeg", "-nostdin", "-loglevel", "error", "-i", target, *args, "-"])
    frames = ff("-map", "0:v", "-vf", "scale=1:1", "-f", "rawvideo", "-pix_fmt", "rgb24")
    pcm = array.array("f", ff("-map", "0:a", "-ac", "1", "-f", "f32le"))
    dialogue = ff("-map", "0:s", "-f", "srt").decode()
    print("AV decoded", len(frames)//3, len(pcm), repr(dialogue), flush=True)
    assert len(frames) == 80*3 and 153600 <= len(pcm) < 154624
    assert dialogue.count("Фрагмент А")==2 and dialogue.count("Фрагмент Б")==2
    for stamp in ("00:00:00,000", "00:00:01,000", "00:00:01,600", "00:00:02,600", "00:00:03,200"):
        assert stamp in dialogue, stamp
    # Compare every output frame to the expected source, then sample the actual
    # preview pipe on both sides of each join. 25 fps at 48 kHz = 1920 samples.
    expected = [(0,25,(1,0,0),400),(25,40,(0,0,1),800),(40,65,(0,1,0),600),(65,80,(1,1,0),1000)]
    with sp.Popen([binary,doc,"--pipe"],stdin=-1,stdout=-1) as proc:
        for first, last, color, tone in expected:
            for i in range(first,last):
                actual = frames[i*3:i*3+3]
                assert tuple(int(c>85) for c in actual)==color, (i,actual,color)
            for i in [first,last-1]:
                proc.stdin.write((json.dumps(dict(op="frame",frame=i*1920,rate=48000,width=64))+"\n").encode())
                proc.stdin.flush()
                header = json.loads(proc.stdout.readline())
                assert header["ok"], header
                raw = proc.stdout.read(header["bytes"])
                assert tuple(int(c>85) for c in raw[2::-1])==color,(i,raw[:3],color)
                block = pcm[1920*i+120:1920*(i+1)-120]
                def power(freq):
                    return abs(sum(v*complex(math.cos(2*math.pi*freq*n/48000),math.sin(2*math.pi*freq*n/48000))
                                   for n,v in enumerate(block)))/len(block)
                scores = {hz:round(power(hz),5) for hz in (400,600,800,1000)}
                assert scores[tone]>.005 and scores[tone]>8*max(v for k,v in scores.items() if k!=tone), (i, scores)
        proc.stdin.close()
        assert proc.wait(timeout=10)==0
    print("PASS 80/80 picture frames, 8 exact preview and decoded master windows, MP4 subtitle joins, no overwrite",flush=True)
