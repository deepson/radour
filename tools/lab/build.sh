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
if [[ ! -f build/.radour-engine-only || ! -f build/c4che/_cache.py || "${RECONFIGURE:-}" = 1 ]] || ! grep -Fxq "PREFIX = '$prefix'" build/c4che/_cache.py; then
    ./waf configure --prefix="$prefix" --optimize --no-phone-home --program-name=DAWLab --cxx17
    touch build/.radour-engine-only
fi
./waf i18n_mo
./waf build -j "$jobs"
./waf install -j "$jobs"
