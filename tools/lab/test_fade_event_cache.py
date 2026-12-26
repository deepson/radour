# SPDX-License-Identifier: GPL-3.0-or-later
"""Build and run only the header-only C++17 probe, without Waf or Ardour."""
import os
from pathlib import Path
import shlex
import subprocess
import tempfile


def main():
    root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="fade-events-") as tmp:
        binary = Path(tmp) / "probe"
        compiler = shlex.split(os.environ.get("CXX", "c++"))
        subprocess.run(compiler + ["-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror", "-pthread",
                                   "-Ilibs/ardour", "tools/lab/test_fade_event_cache.cc", "-o", binary],
                       cwd=root, check=True, timeout=60)
        subprocess.run([binary], cwd=tmp, check=True, timeout=10)


if __name__ == "__main__":
    main()
