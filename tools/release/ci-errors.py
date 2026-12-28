# SPDX-License-Identifier: GPL-3.0-or-later
"""Expose a bounded compiler/test diagnostic even when Actions logs require login."""
from pathlib import Path
import re
import sys

log = Path(sys.argv[1])
if log.is_file():
    lines = log.read_text(errors="replace").splitlines()
    report = [line[:320] for line in lines if re.search(
        r"^error(\[|:)|^ *-->|^test .* FAILED$|panicked at|^failures:|^ *Caused by:|"
        r"undefined reference|cannot find -l|not found|fatal error:|^ *left:|^ *right:|"
        r"^ *assertion |^ *[0-9]+ \||^ *[a-z]+: .*requires |^  = note:|^ *\S+Error:", line)]
    # Waf emits many unrelated probes and compiler warnings. Keep real errors first.
    important = [line[:400] for line in lines if re.search(
        r"fatal error:|: error:|^error(:|\[)|^dpkg-shlibdeps:|undefined reference|cannot find -l", line)]
    excerpt = important[:6] + [line[:320] for line in lines[-12:] if line[:320] not in important[:6]]
    excerpt.extend(line for line in report[:6] if line not in excerpt)
    if excerpt:
        text = "\n".join(excerpt)[:4500].replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print("::error title=Radour Linux checks::" + text)
