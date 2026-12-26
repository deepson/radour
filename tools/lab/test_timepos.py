# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify the installed libtemporal. PREFIX overrides the configured Waf prefix."""
import ast
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]


def main():
    cache = {}
    for line in (ROOT / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"}:
            cache[key] = ast.literal_eval(value)

    override = os.environ.get("PREFIX")
    base = Path(override) / "lib" if override else Path(cache.get("LIBDIR", Path(cache["PREFIX"]) / "lib"))
    lib = (base / "ardour9").resolve(strict=True)
    temporal = (lib / "libtemporal.so.0").resolve(strict=True)
    pbd = (lib / "libpbd.so.4").resolve(strict=True)
    print(f"{temporal}  sha256={hashlib.sha256(temporal.read_bytes()).hexdigest()}", flush=True)

    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    flags += ["-D" + d for d in cache["DEFINES"]]
    flags += ["-Ilibs", "-Ilibs/temporal", "-Ilibs/pbd", "-Ibuild/libs/pbd", "-Ibuild/libs/temporal"]
    flags += ["tools/lab/test_timepos.cc", temporal, pbd, f"-Wl,-rpath-link,{lib}"]
    flags += subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "glibmm-2.4", "libxml-2.0"], text=True
    ).split()
    with tempfile.TemporaryDirectory(prefix="timepos-") as tmp:
        test = Path(tmp) / "test_timepos"
        subprocess.run(flags + ["-o", test], cwd=ROOT, check=True)
        env = {"HOME": tmp, "LC_ALL": "C", "LD_LIBRARY_PATH": str(lib)}
        subprocess.run([test], env=env, cwd=tmp, check=True)


if __name__ == "__main__":
    main()
