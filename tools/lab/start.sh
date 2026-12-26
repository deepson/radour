#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
base="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
remember="$base/lib/ardour9/dawlab-remember-windows"
if [[ $# -eq 0 && -z ${DAWLAB_WINDOWS_DATA_HOME:-} && -z ${DAWLAB_WINDOWS_RESUME_SKIP:-} &&
      -f "$remember" && -x "$remember" && ! -L "$remember" ]]; then
    exec "$remember" --resume
fi
unset DAWLAB_WINDOWS_RESUME_SKIP
export ARDOUR_DLL_PATH="$base/lib/ardour9"
export ARDOUR_DATA_PATH="$base/share/ardour9"
export ARDOUR_CONFIG_PATH="$base/etc/ardour9"
export DAWLAB_LOCALEDIR="$ARDOUR_DATA_PATH/locale"
export SUIL_MODULE_DIR="$ARDOUR_DLL_PATH"
if [[ -f "$base/runtime/yabridge/libyabridge-vst2.so" ]]; then
    export DAWLAB_YABRIDGE_LIBDIR="$base/runtime/yabridge"
fi
export LD_LIBRARY_PATH="$ARDOUR_DLL_PATH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export VAMP_PATH="$ARDOUR_DLL_PATH/vamp${VAMP_PATH:+:$VAMP_PATH}"
export GTK_PATH="$ARDOUR_CONFIG_PATH:$ARDOUR_DLL_PATH${GTK_PATH:+:$GTK_PATH}"
export UBUNTU_MENUPROXY="" ARDOUR_SELF="$base/start.sh"
# PROGRAM_NAME=DAWLab isolates config and cache from the stock Ardour profile.
# Waf keeps earlier executable versions when the Git revision increases.
version="$(find "$ARDOUR_DLL_PATH" -maxdepth 1 -type f -executable -name 'ardour-9.[0-9]*' -printf '%f\n' | sort -V | tail -n 1)"
[[ -n "$version" ]] || { echo "Не найден исполняемый файл DAW Lab" >&2; exit 1; }
exec "$ARDOUR_DLL_PATH/$version" "$@"
