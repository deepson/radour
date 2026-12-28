#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
root=$(dirname "$(realpath "${BASH_SOURCE[0]}")")
gpui="${RADOUR_GPUI:-$root/local/GPUI}"
if [[ -z "${RADOUR_GPUI:-}" && -x "$root/GPUI/start.sh" ]]; then
    gpui="$root/GPUI"
elif [[ -z "${RADOUR_GPUI:-}" && ! -x "$gpui/start.sh" && -x "$root/../GPUI/start.sh" ]]; then
    gpui="$root/../GPUI"
fi
if [[ ! -x "$gpui/start.sh" || ! -x "$gpui/bin/daw-lab" || ! -x "$gpui/host/dawlab-engine" ]]; then
    echo "Missing Radour GPUI or audio engine at $gpui. Build with tools/release/build-linux.sh or set RADOUR_GPUI." >&2
    exit 1
fi
# --gpui remains a compatibility spelling, never a choice of engine.
if [[ ${1:-} == --gpui ]]; then shift; fi
case "${1:-}" in
    --box|--check-box|--music-editor)
        echo "The GTK application was retired. Use ./run.sh or ./run.sh --music." >&2
        exit 2 ;;
    --new-project) shift; set -- --new "$@" ;;
    --demo) shift; set -- --cinema "$@" ;;
    --music-wav|--video-export)
        mode=$1
        shift
        studio="${PREFIX:-$root/local/Studio}"
        if [[ $mode == --music-wav ]]; then
            exec python3 -B "$root/tools/lab/music/render.py" "$gpui/host" "$studio" "$@"
        fi
        exec python3 -B "$root/tools/lab/music/video.py" "$gpui" "$studio" "$@" ;;
esac
if [[ ${1:-} == --music ]]; then
    shift
    exec python3 -B "$root/tools/lab/music/start.py" "$gpui" "$@"
fi
if [[ ${1:-} == --cut ]]; then
    shift
    set -- --ardour "$gpui/examples/Studio/Studio.ardour" --live --video "$gpui/examples/Studio.mkv" --append-video "$gpui/examples/grid.mp4" --append-subs "$gpui/examples/grid.srt" "$@"
fi
if [[ ${1:-} == --cinema ]]; then
    shift
    # Dedicated demo layout. Keep the existing layout profile intact.
    export XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}/daw-lab/examples/cinema"
    set -- --ardour "$gpui/examples/Studio/Studio.ardour" --live --video "$gpui/examples/Studio.mkv" --subs "$gpui/examples/Studio.ass" "$@"
fi
if [[ ${1:-} == --reference ]]; then
    if (( $# != 1 )); then echo 'Сравнение открывает только учебную сессию Studio.' >&2; exit 2; fi
    export XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}/daw-lab/examples/reference"
    exec "$gpui/start.sh" --ardour "$gpui/examples/Studio/Studio.ardour" --live \
        --lua "$root/tools/lab/engine/reference.lua"
fi
if [[ ${1:-} == --edits ]]; then
    if (( $# != 1 )); then echo 'Пример монтажа открывает только учебную сессию Studio.' >&2; exit 2; fi
    # The lesson adjusts zoom and waveform preferences. Preserve the regular profile.
    export XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}/daw-lab/examples/edits"
    exec "$gpui/start.sh" --ardour "$gpui/examples/Studio/Studio.ardour" --live \
        --video "$gpui/examples/Studio.mkv" --lua "$root/tools/lab/engine/edits.lua"
fi
if [[ ${1:-} == --workspace ]]; then
    shift
    set -- --ardour "$gpui/examples/Studio/Studio.ardour" --live --video "$gpui/examples/Studio.mkv" "$@"
fi
if [[ ${1:-} == --example ]]; then
    shift
    set -- --ardour "$gpui/examples/Base/Base.ardour" "$@"
fi
exec "$gpui/start.sh" "$@"
