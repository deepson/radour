#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
umask 077
case "${1:-}" in
    --recover-take) exec "$here/bin/daw-lab" "$@" ;;
    --session)
        [[ $# == 1 ]] || { echo '--session only opens the bundled Base example' >&2; exit 2; }
        mkdir -p "$here/copies"
        exec "$here/bin/ardour_session" "$here/host/dawlab-engine" \
            "$here/examples/Base/Base.ardour" "$here/copies" ;;
    --film)
        shift
        set -- --video "$here/examples/grid.mp4" --srt "$here/examples/grid.srt" "$@" ;;
esac
mkdir -p "$here/exports"
exec "$here/bin/daw-lab" --samples "$here/examples" --out "$here/exports" "$@"
