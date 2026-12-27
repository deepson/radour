#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
umask 077
case "${1:-}" in
    --version|--recover-take|--list-group|--recover-group|--audio-streams|--extract-stream|--encode-set|--list-passes|--split-passes|--recover-passes|--list-playlists|--list-takes|--analyze-playlist|--analyze-strip|--compare-takes|--render-playlist|--render-strip|--analyze-mix|--render-mix) exec "$here/bin/daw-lab" "$@" ;;
    --session)
        [[ $# == 1 ]] || { echo '--session only opens the bundled Base example' >&2; exit 2; }
        mkdir -p "$here/copies"
        exec "$here/bin/ardour_session" "$here/host/dawlab-engine" \
            "$here/examples/Base/Base.ardour" "$here/copies" ;;
    --film)
        shift
        set -- --video "$here/examples/grid.mp4" --srt "$here/examples/grid.srt" "$@" ;;
esac
# On GPU-less hosts keep Mesa's CPU renderer from saturating the cores
# needed for recording. Leave desktop GPU setups and explicit choices alone.
if [[ ! -e /dev/dri && ! -v LP_NUM_THREADS ]]; then
    export LP_NUM_THREADS=2
fi
mkdir -p "$here/exports"
exec "$here/bin/daw-lab" --samples "$here/examples" --out "$here/exports" "$@"
