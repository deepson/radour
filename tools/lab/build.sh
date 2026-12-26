#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
default_prefix="$PWD/local/Studio"
if [[ -f build/c4che/_cache.py ]] && grep -Fxq "PREFIX = '$(realpath -m ../Studio)'" build/c4che/_cache.py; then
    default_prefix="$(realpath -m ../Studio)"
fi
prefix="$(realpath -m "${PREFIX:-$default_prefix}")"
jobs="${JOBS:-6}"
target="${CARGO_TARGET_DIR:-$PWD/rust-daw/target}"
cargo build --manifest-path rust-daw/Cargo.toml --release --locked -p daw-cues --target-dir "$target"
archive=rust-daw/target/release/libdaw_cues.a
if ! cmp -s "$target/release/libdaw_cues.a" "$archive"; then
    install -Dm644 "$target/release/libdaw_cues.a" "$archive"
fi
if [[ ! -f build/c4che/_cache.py || "${RECONFIGURE:-}" = 1 ]] || ! grep -Fxq "PREFIX = '$prefix'" build/c4che/_cache.py; then
    ./waf configure --prefix="$prefix" --optimize --no-phone-home --freedesktop --program-name=DAWLab --cxx17
fi
./waf i18n_mo
./waf build -j "$jobs"
./waf install -j "$jobs"
install -m755 tools/lab/start.sh tools/lab/start-demo.sh "$prefix/"
if [[ "$(uname -s)" == Linux ]]; then
    for tool in installer windows_vst rt_check groups scan_windows launch_windows remember_windows rt_compare rt_trace compat_check pair_windows graphics_check; do
        install -Dm755 "tools/lab/distribution/$tool.py" "$prefix/lib/ardour9/dawlab-${tool//_/-}"
    done
fi
