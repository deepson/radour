#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
umask 077
# Installed applications are immutable. Never write session data to /opt.
data="${RADOUR_DATA_HOME:-}"
if [[ -z "$data" ]]; then
    if [[ -f "$here/../RADOUR-VERSION" || ! -w "$here" ]]; then
        data="${XDG_DATA_HOME:-}"
        [[ $data == /* ]] || data="$HOME/.local/share"
        data="$data/radour"
    else
        data="$here"
    fi
fi
[[ "$data" == /* ]] || { echo 'RADOUR_DATA_HOME must be absolute' >&2; exit 2; }
if (( $# == 0 )); then
    set -- --new Untitled
elif [[ $1 == *.ardour && $1 != -* ]]; then
    file=$1
    shift
    set -- --ardour "$file" --live "$@"
fi
case "${1:-}" in
    --help|-h|-V|--version|--recover-take|--list-group|--recover-group|--audio-streams|--extract-stream|--encode-set|--list-passes|--split-passes|--recover-passes|--list-playlists|--list-takes|--analyze-playlist|--analyze-strip|--compare-takes|--render-playlist|--render-strip|--analyze-mix|--render-mix) exec "$here/bin/daw-lab" "$@" ;;
    --session)
        [[ $# == 1 ]] || { echo '--session only opens the bundled Base example' >&2; exit 2; }
        mkdir -p "$data/copies"
        exec "$here/bin/ardour_session" "$here/host/dawlab-engine" \
            "$here/examples/Base/Base.ardour" "$data/copies" ;;
    --film)
        shift
        set -- --video "$here/examples/grid.mp4" --srt "$here/examples/grid.srt" "$@" ;;
esac
# On GPU-less hosts keep Mesa's CPU renderer from saturating the cores
# needed for recording. Leave desktop GPU setups and explicit choices alone.
if [[ ! -e /dev/dri && ! -v LP_NUM_THREADS ]]; then
    export LP_NUM_THREADS=2
fi
mkdir -p "$data/exports"
exec "$here/bin/daw-lab" --samples "$here/examples" --out "$data/exports" "$@"
