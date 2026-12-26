#!/bin/sh
# Use only the checkout's optional private toolchain or the caller's Cargo.
set -eu
cd "$(dirname "$0")"
common=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
if test -n "$common"; then
    toolroot="${common%/*}/local/rust-dev"
    for channel in 1.100.1 stable; do
        test -d "$toolroot/cargo/registry" || break
        test -x "$toolroot/rustup/toolchains/$channel-x86_64-unknown-linux-gnu/bin/rustc" || continue
        export RUSTUP_HOME="${RUSTUP_HOME:-$toolroot/rustup}" CARGO_HOME="${CARGO_HOME:-$toolroot/cargo}"
        export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-$channel}"
        break
    done
fi
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
exec cargo "$@"
