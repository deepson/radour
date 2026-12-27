#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# An explicit kit applies to both the editor and its offline exporters. Never
# silently switch to a different engine when the selected kit is incomplete.
select_gpui() {
    gpui="${RADOUR_GPUI:-$root/local/GPUI}"
    if [[ -z "${RADOUR_GPUI:-}" && ! -x "$gpui/$1" ]]; then gpui="$root/../GPUI"; fi
    if [[ ! -x "$gpui/$1" ]]; then
        echo "Не найден компонент GPUI $1 в $gpui. Проверьте RADOUR_GPUI." >&2
        exit 1
    fi
}
case "${1:-}" in
    --gpui)
        shift
        select_gpui start.sh
        if [[ ! -x "$gpui/start.sh" || ! -x "$gpui/bin/daw-lab" ]]; then
            echo "Распакуйте GPUI в $root/local или рядом с Git-проектом." >&2
            exit 1
        fi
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
        exec "$gpui/start.sh" "$@" ;;
    --box|--new-project|--check-box)
        action=$1
        shift
        name=DAW-Lab-Linux-65
        manifest=5b5e38c7b57e2a44f742deba383201108533380333172c66a303db40e25c4570
        if [[ -e "$root/local/DAW-Lab-Linux-67" || -e "$root/../DAW-Lab-Linux-67" || -L "$root/local/DAW-Lab-Linux-67" || -L "$root/../DAW-Lab-Linux-67" ]]; then
            name=DAW-Lab-Linux-67
            manifest=0c188e3b706037902ea23c66b3f0af40b47f4056c79c74e03f4fb0be91812a61
        elif [[ -e "$root/local/DAW-Lab-Linux-66" || -e "$root/../DAW-Lab-Linux-66" || -L "$root/local/DAW-Lab-Linux-66" || -L "$root/../DAW-Lab-Linux-66" ]]; then
            name=DAW-Lab-Linux-66
            manifest=30f5e164e5ac4150f51095be9dcbdec8bb5ac5f306e5f36f5939e92f840f8d9f
        fi
        box="$root/local/$name"
        if [[ ! -e "$box" && ! -L "$box" ]]; then box="$root/../$name"; fi
        if [[ ! -d "$box" || -L "$box" || ! -f "$box/SHA256SUMS" ]]; then
            echo "Распакуйте $name в $root/local или рядом с Git-проектом." >&2
            exit 1
        fi
        if ! (cd -- "$box" &&
              printf '%s  SHA256SUMS\n' "$manifest" | sha256sum --strict --quiet --check - &&
              sha256sum --strict --quiet --check SHA256SUMS) >&2; then
            echo "Контрольные суммы $name не совпали. Запуск отменён." >&2
            exit 1
        fi
        case "$action" in
            --check-box)
                [[ -x "$box/start.sh" && -x "$box/bin/dawlab-new-project" ]]
                printf 'OK  %s\n' "$(cd -- "$box" && pwd -P)"
                exit 0 ;;
            --new-project) exec "$box/bin/dawlab-new-project" "$@" ;;
            --box) exec "$box/start.sh" "$@" ;;
        esac ;;
esac
studio="${PREFIX:-$root/local/Studio}"
if [[ -z "${PREFIX:-}" && ! -x "$studio/start.sh" ]]; then studio="$root/../Studio"; fi
if [[ ! -x "$studio/start.sh" ]]; then
    echo "Сначала выполните tools/lab/build.sh или задайте PREFIX для готовой сборки." >&2
    exit 1
fi
if [[ ${1:-} == --video-export ]]; then
    shift
    select_gpui bin/daw-video
    [[ -x "$gpui/host/dawlab-engine" ]] || { echo "В $gpui отсутствует хост DAW." >&2; exit 1; }
    exec python3 -B "$root/tools/lab/music/video.py" "$gpui" "$studio" "$@"
fi
if [[ ${1:-} == --music-wav ]]; then
    shift
    select_gpui host/dawlab-engine
    exec python3 -B "$root/tools/lab/music/render.py" "$gpui/host" "$studio" "$@"
fi
if [[ ${1:-} == --music-editor ]]; then
    shift
    select_gpui host/lv2
    export LV2_PATH="$gpui/host/lv2:$studio/lib/ardour9/LV2:${LV2_PATH:-$HOME/.lv2:/usr/local/lib/lv2:/usr/lib/lv2:/usr/local/lib64/lv2:/usr/lib64/lv2}"
fi
if [[ ${1:-} == --demo ]]; then
    if [[ ! -r "$studio/Examples/Studio/Studio.ardour" ]]; then
        echo "Создайте пример командой python3 tools/lab/make_demo.py --bin \"$studio/bin\" \"$studio/Examples/Studio\"" >&2
        exit 1
    fi
    exec "$studio/start-demo.sh"
fi
exec "$studio/start.sh" "$@"
