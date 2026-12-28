#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
case "${1:-}" in
    --quick|'') ;;
    *) echo 'Usage: tools/release/check.sh [--quick]' >&2; exit 2 ;;
esac
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_TARGET_DIR
CARGO_TARGET_DIR=$(realpath -m "${CARGO_TARGET_DIR:-$PWD/rust-daw/target}")
version=$(cat VERSION)
[[ $version =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]
for script in run.sh install.sh tools/release/aur/*.sh tools/release/*.sh tools/release/linux/*.sh tools/lab/build.sh; do
    bash -n "$script"
done
sh -n rust-daw/dev.sh
python3 -B rust-daw/tools/verify.py
python3 -B tools/lab/check_book.py
python3 -B tools/release/check-locales.py
python3 -B tools/lab/distribution/test_audit.py
python3 -B tools/release/linux/test_launcher.py
python3 -B tools/release/linux/test_music_template.py
python3 -B tools/release/linux/test_wine_kit.py
python3 -B tools/release/linux/test_engine_runtime.py
bash tools/lab/test_cuebook.sh --core
(
    cd rust-daw
    cargo metadata --format-version 1 --no-deps --locked | python3 -c '
import json,sys
data=json.load(sys.stdin)
release=sys.argv[1]
wanted=release + (".0" if release.count(".")==1 else "")
if not data["packages"] or any(p["version"] != wanted for p in data["packages"]):
    raise SystemExit("Cargo workspace version differs from VERSION")
' "$version"
    cargo fmt --all -- --check
)
if [[ ${1:-} == --quick ]]; then exit 0; fi
for cmd in ffmpeg ffprobe flac; do
    command -v "$cmd" >/dev/null || { echo "Missing test dependency: $cmd" >&2; exit 1; }
done
(
    scratch=$(mktemp -d)
    trap 'rm -rf -- "$scratch"' EXIT
    g++ -std=c++17 -Wall -Wextra -Werror tools/lab/engine/test_cycle_clock.cc -o "$scratch/test-cycle-clock"
    "$scratch/test-cycle-clock"
)
cd rust-daw
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --workspace --locked
test "$("$CARGO_TARGET_DIR/debug/daw-lab" --version)" = "Radour $version"
python3 -B tools/verify.py --bin "$CARGO_TARGET_DIR/debug"
