#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# The measurement uses only tmpfs for synthetic sessions. Keep just the CSV.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../../.." && pwd -P)"
studio="$(python3 -B - "$repo/build/c4che/_cache.py" <<'PY'
import ast, sys
from pathlib import Path
for line in Path(sys.argv[1]).read_text().splitlines():
    if line.startswith("PREFIX = "):
        print(Path(ast.literal_eval(line.partition(" = ")[2])).resolve(strict=True))
        break
else:
    raise SystemExit("Missing configured PREFIX")
PY
)"
results="${1:?Pass a new directory to keep the CSV}"
shift
probe=pending_phases.py
if [[ "${1:-}" == --region-parts ]]; then
    probe=region_phases.py
    shift
fi
mkdir -m 700 -- "$results"
results="$(cd "$results" && pwd -P)"
mounts=()
for dir in /usr /etc /bin /lib /lib64; do
    if [[ -d "$dir" ]]; then mounts+=(--ro-bind "$dir" "$dir"); fi
done
exec bwrap --die-with-parent --unshare-net --unshare-pid --clearenv \
    "${mounts[@]}" --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run \
    --ro-bind "$repo" "$repo" --ro-bind "$studio" "$studio" \
    --bind "$results" /results --chdir "$repo" --setenv HOME /tmp \
    --setenv PATH /usr/bin:/bin --setenv LC_ALL C \
    -- /usr/bin/python3 -B "tools/lab/perf/$probe" --csv /results/data.csv "$@"
