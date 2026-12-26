# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a tiny PCM reference against an existing Waf build, then compare in Rust."""
import ast
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
if len(sys.argv) != 2:
    raise SystemExit("usage: native.py PATH_TO_CONFIGURED_ARDOUR_TREE")
ROOT = Path(sys.argv[1]).resolve(strict=True)
BUILD = ROOT / "build"
libardour = BUILD / "libs/ardour/libardour.so"
fingerprint = hashlib.sha256(libardour.read_bytes()).hexdigest()
cache = {}
for line in (BUILD / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

libs = sorted({str(p.parent) for p in (BUILD / "libs").rglob("*.so")})
includes = [ROOT / "libs", BUILD / "libs", BUILD / "libs/ardour", BUILD / "libs/pbd"]
includes.extend(p for p in (ROOT / "libs").iterdir() if p.is_dir())
for key, value in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(Path(p) for p in value if p)
flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
flags += ["-D" + d for d in cache["DEFINES"]]
flags += ["-I" + str(p) for p in dict.fromkeys(includes)]
flags += [HERE / "native.cc", libardour, "-Wl,-rpath-link," + ":".join(libs)]
flags += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "libxml-2.0"], text=True).split()
with tempfile.TemporaryDirectory(prefix="routing-native-") as tmp:
    exe = Path(tmp) / "native"
    pcm = Path(tmp) / "native.pcm"
    subprocess.run(flags + ["-o", exe], cwd=ROOT, check=True)
    env = {"HOME": tmp, "LC_ALL": "C", "LD_LIBRARY_PATH": ":".join(libs)}
    with pcm.open("wb") as out:
        subprocess.run([exe], cwd=tmp, env=env, stdout=out, check=True)
    if fingerprint != hashlib.sha256(libardour.read_bytes()).hexdigest():
        raise RuntimeError("libardour changed while the reference was running")
    print("libardour.so sha256", fingerprint, flush=True)
    data = pcm.read_bytes()
    if len(data) != 69 * 127 * 7 * 4:
        raise ValueError(f"Unexpected reference size: {len(data)}")
    print("libardour PCM sha256", hashlib.sha256(data).hexdigest(), flush=True)
    subprocess.run(["cargo", "test", "--offline", "--locked", "-j1", "-p", "daw-lab-audio",
                    "--test", "routing", "--", "--ignored", "--exact", "native_pcm"],
                   cwd=HERE.parents[1], env={**os.environ, "ROUTING_PCM": str(pcm)}, check=True)
