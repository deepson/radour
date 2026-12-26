#!/usr/bin/env python3
"""Check plan coverage. With --bin, exercise the offline audio and FilmCraft workflows."""
import argparse
import csv
from graphlib import TopologicalSorter
import json
import os
from pathlib import Path
import subprocess
import tempfile
import wave

base = Path(__file__).resolve().parents[1]
def table(filename):
    with (base / "docs" / filename).open(encoding="utf-8-sig", newline="") as src:
        return list(csv.reader(src))[1:]

def validate():
    features = table("parity.csv")
    tasks = table("backlog.csv")
    graph = {r[0]:r[8].split() for r in tasks}
    assert len(graph)==len(tasks)==331
    assert len(features)==len(set(f[0] for f in features))==272
    assert sum(f[4]=="Паритет" for f in features)==240
    assert all(f[5]=="Обязательно" for f in features)
    assert all(t[12]=="Обязательно" for t in tasks)
    assert all(d in graph for v in graph.values() for d in v)
    assert len(list(TopologicalSorter(graph).static_order()))==len(tasks)
    assert sorted(t[4] for t in tasks if t[4])==sorted(f[0] for f in features)
    for f in features:
        t=next(t for t in tasks if t[4]==f[0])
        assert t[5:8]==[f[3],f[7],f[8]],f[0]
    print("272 scenarios / 331 tasks. All required. Dependency graph OK.")

def demo(binaries):
    binaries=binaries.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        folder=Path(tmp)
        env=dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_CACHE_HOME=tmp, XDG_DATA_HOME=tmp)
        def run(exe,*args,**kwargs):
            suffix=".exe" if os.name=="nt" else ""
            return subprocess.check_output([binaries/(exe+suffix),*args],cwd=folder,env=env,timeout=120,**kwargs)
        for exe,options,filename in [("daw-control",[],"controls.json"),("daw-video",["--catalog"],"filmcraft-catalog.json")]:
            assert json.loads(run(exe,*options))==json.loads((base/"docs"/filename).read_text(encoding="utf-8"))
        run("daw-lab","--render","beat.wav")
        with wave.open(str(folder/"beat.wav")) as audio:
            assert (audio.getnchannels(),audio.getframerate(),audio.getsampwidth(),audio.getnframes())==(1,48000,3,768000)
        video=base/"examples/grid.mp4"
        before=json.loads(run("daw-video",video,"--cut","1.5","--trim-out","3","--save","test.fcproj","--mp4","film.mp4"))
        info=json.loads(run("daw-video","test.fcproj"))
        assert info==before and len(info["video"])==2 and abs(info["seconds"]-3.003)<0.001
        request=dict(op="mix",wav=str(folder/"beat.wav"),path=str(folder/"with-mix.mp4"))
        response=run("daw-video","test.fcproj","--pipe",input=(json.dumps(request)+'\n{"op":"info"}\n').encode()).splitlines()
        assert json.loads(response[0])["ok"] and json.loads(response[1])["result"]==info
        assert (folder/"film.mp4").stat().st_size>0 and (folder/"with-mix.mp4").stat().st_size>0
        assert (folder/"film.mp4").read_bytes()!=(folder/"with-mix.mp4").read_bytes()
        print("Registry, PCM, cut, trim, save, reopen, MP4 with both soundtracks OK.")

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin",type=Path,help="Directory with the three compiled executables")
    args=parser.parse_args()
    validate()
    if args.bin:
        demo(args.bin)
