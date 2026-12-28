#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build as a normal user. Only the finished .run installer needs root.
set -euo pipefail
root=$(cd "$(dirname "$0")" && pwd -P)
cd "$root"
case ${1:-} in
    --help|-h)
        echo 'Usage: ./install.sh [--build-only]   Build and install Radour under /opt/radour'
        echo '       ./install.sh --remove         Remove an existing .run installation'
        exit 0 ;;
    --remove)
        run="$root/local/installer/current.run"
        [[ -f "$run" ]] || { echo 'Run the downloaded .run with --remove instead' >&2; exit 1; }
        exec sudo bash "$run" --remove ;;
    ''|--build-only) ;;
    *) echo 'See ./install.sh --help' >&2; exit 2 ;;
esac
(( EUID != 0 )) || { echo "Run install.sh without sudo. It will request privileges only for installation." >&2; exit 1; }
mkdir -p local/installer
out=$(mktemp -d "$root/local/installer/build-XXXXXXXX")
tools/release/build-linux.sh --output "$out/GPUI"
tools/release/package-linux.sh --kit "$out/GPUI" --out "$out"
run="$out/radour-$(cat VERSION)-linux-x86_64.run"
bash "$run" --check
echo "Local installer: $run"
if [[ ${1:-} != --build-only ]]; then
    sudo bash "$run" --install
    ln -sfn "$run" local/installer/current.run
fi
