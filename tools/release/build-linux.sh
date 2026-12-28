#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# P0-A10. Build an in-tree Linux developer installation from this checkout.
set -euo pipefail

usage() {
    cat <<'HELP'
Radour 0.5.0 · Linux x86-64
  tools/release/build-linux.sh [--output DIR] [--winhost-sources DIR]
  tools/release/build-linux.sh --tree DIR [--studio DIR] [--output DIR]
  tools/release/build-linux.sh --check
  tools/release/build-linux.sh --smoke [--output DIR]

Default: build Waf + Rust and install to a NEW local/GPUI directory.
  --tree DIR    Reuse a matching, previously built Waf tree (skip Waf).
  --studio DIR  CLI installation to use with --tree (default TREE/local/Studio).
  --output DIR  GPUI installation directory (default CHECKOUT/local/GPUI).
  --xvfb FILE   Install a trusted local Xvfb for embedded plugin editors.
  --winhost-sources DIR  Build Windows VST support from pinned local archives.
                Requires an adjacent Wine kit. See doc/lab/build-linux.md.
  --check       Check build prerequisites without downloading or installing.
  --smoke       Check an existing installation without a GUI or audio device.
  JOBS          Parallel build jobs (default 2).
  CARGO_TARGET_DIR, CARGO_NET_OFFLINE and RUSTUP_TOOLCHAIN are respected.
See doc/lab/build-linux.md for prerequisites, test scope and limitations.
HELP
}
fail() { printf 'Radour — %s\n' "$*" >&2; exit 1; }

root=$(cd "$(dirname "$0")/../.." && pwd -P)
helpers="$root/tools/release/linux"
mode=build
output="$root/local/GPUI"
tree=
studio=
winhost=
xvfb=
while (( $# )); do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        --check|--smoke)
            [[ "$mode" == build ]] || fail 'choose only one mode'
            mode="${1#--}" ;;
        --output|--tree|--studio|--winhost-sources|--xvfb)
            (( $# >= 2 )) && [[ -n "$2" && "$2" != --* ]] || fail "missing path after $1"
            case "$1" in
                --output)
                    [[ ! -L "$2" ]] || fail 'refusing an output symlink'
                    output=$(realpath -m "$2") ;;
                --xvfb) xvfb=$(realpath -e "$2") ;;
                --winhost-sources) winhost=$(realpath -e "$2") ;;
                --tree) tree=$(realpath -e "$2") ;;
                --studio) studio=$(realpath -e "$2") ;;
            esac
            shift ;;
        *) fail "unknown option $1" ;;
    esac
    shift
done

[[ -z "$studio" || -n "$tree" ]] || fail '--studio requires --tree'
[[ "$mode" == build || -z "$tree" ]] || fail '--tree is a build option'
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'this script targets Linux x86-64'
if [[ -n "$xvfb" ]]; then
    [[ "$mode" != smoke && -f "$xvfb" && -x "$xvfb" ]] || fail '--xvfb needs an executable file in build or check mode'
    readelf -h "$xvfb" >/dev/null || fail '--xvfb needs an ELF binary'
elif [[ "$mode" != smoke && ! -x /usr/bin/Xvfb ]]; then
    echo 'Without Xvfb embedded editors are unavailable. Install Xvfb or use --xvfb FILE.' >&2
fi
if [[ -n "$winhost" ]]; then
    [[ "$mode" != smoke ]] || fail '--winhost-sources is a build option'
    [[ -d "$winhost" ]] || fail 'expected a directory of winhost archives'
    [[ "$(basename "$output")" == GPUI ]] || fail 'the Windows host requires a GPUI installation directory'
    python3 -c 'import sys; sys.exit(sys.version_info < (3, 12))' || fail 'winhost needs Python 3.12+'
    for tool in wineg++ patch ninja; do
        command -v "$tool" >/dev/null || fail "missing winhost tool $tool"
    done
    pkg-config --exists dbus-1 libsystemd xcb || fail 'missing winhost development libraries'
    python3 -B "$root/tools/lab/winhost/inputs.py" "$winhost"
    python3 -B "$helpers/wine_kit.py" --parent "$(dirname "$output")"
fi
if [[ "$mode" == smoke ]]; then
    exec python3 -B "$helpers/smoke.py" "$output"
fi

missing=()
for cmd in python python3 pkg-config git clang g++ make cargo rustc msgfmt readelf ffmpeg ffprobe flac; do
    command -v "$cmd" >/dev/null || missing+=("$cmd")
done
if command -v pkg-config >/dev/null; then
    for dep in alsa jack libpipewire-0.3 glibmm-2.4 giomm-2.4 sndfile fftw3f libxml-2.0 \
        libcurl libarchive liblo taglib vamp-sdk vamp-hostsdk rubberband aubio samplerate \
        flac ogg 'lv2 >= 1.18.6' lilv-0 serd-0 sord-0 sratom-0 cairomm-1.0 pangomm-1.4 \
        wayland-client xkbcommon x11 xtst xcomposite xrandr xi fontconfig libpng zlib; do
        pkg-config --exists "$dep" || missing+=("pkg-config($dep)")
    done
fi
if (( ${#missing[@]} )); then
    printf 'Missing %s\n' "${missing[@]}" >&2
    fail 'see doc/lab/build-linux.md'
fi
# Waf does not probe all headers used directly by the engine or its helpers.
g++ -std=c++17 -x c++ -fsyntax-only - <<'CPP'
#include <boost/version.hpp>
#include <boost/ptr_container/ptr_list.hpp>
#include <nlohmann/json.hpp>
#include <filesystem>
static_assert(BOOST_VERSION >= 106800, "Boost 1.68+ required");
CPP
python -c 'import sys; sys.exit(sys.version_info.major != 3)' || fail 'waf needs python pointing to Python 3'
python3 -c 'import sys; sys.exit(sys.version_info < (3, 10))' || fail 'Python 3.10+ required'
cargo --version
rustc --version
cargo metadata --manifest-path "$root/rust-daw/Cargo.toml" --locked --no-deps --format-version 1 >/dev/null
if [[ "$mode" == check ]]; then
    echo 'PASS preliminary Linux toolchain and pkg-config checks. Waf and Cargo verify the full build.'
    exit 0
fi

jobs="${JOBS:-2}"
[[ "$jobs" =~ ^[1-9][0-9]*$ ]] || fail 'JOBS must be a positive integer'
[[ ! -e "$output" && ! -L "$output" ]] || fail "choose a new --output directory, $output already exists"
export CARGO_BUILD_JOBS="$jobs"
CARGO_TARGET_DIR=$(realpath -m "${CARGO_TARGET_DIR:-$root/rust-daw/target}")
export CARGO_TARGET_DIR
cd "$root"
if [[ -z "$tree" ]]; then
    tree="$root"
    studio="$root/local/Studio"
    PREFIX="$studio" JOBS="$jobs" tools/lab/build.sh
fi
studio="${studio:-$tree/local/Studio}"
for file in c4che/_cache.py libs/ardour/libardour.so libs/backends/dummy/libdummy_audiobackend.so \
    libs/backends/jack/libjack_audiobackend.so libs/LV2/a-comp.lv2/manifest.ttl \
    libs/LV2/a-eq.lv2/manifest.ttl libs/LV2/reasonablesynth.lv2/manifest.ttl; do
    [[ -s "$tree/build/$file" ]] || fail "missing $tree/build/$file"
done
for tool in ardour9-lua dawlab9-new_session; do
    [[ -x "$studio/bin/$tool" ]] || fail "missing $studio/bin/$tool"
done

python3 -B tools/lab/engine/build.py "$output/host" --tree "$tree" --installed --check-headers

# A single feature graph avoids rebuilding the audio, core and desktop
# libraries just for the two installed example clients.
cargo build --locked --manifest-path rust-daw/Cargo.toml --release --workspace \
    --lib --bins --example engine --example ardour_session

# Build and test at the destination's filesystem before exposing the new kit.
mkdir -p "$(dirname "$output")"
stage=$(mktemp -d "$(dirname "$output")/.radour-build-XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir "$stage/bin" "$stage/examples"
release="$CARGO_TARGET_DIR/release"
install -m 755 "$release"/{daw-lab,daw-control,daw-video} "$release"/examples/{engine,ardour_session} "$stage/bin/"
install -m 755 "$helpers/start.sh" "$stage/start.sh"
install -m 644 rust-daw/examples/{Etude.wav,Studio.ass,grid.mp4,grid.srt,pattern.lua} "$stage/examples/"
engine_options=(--tree "$tree" --installed --rust-analysis "$release/libradour_analysis.a")
if [[ -n "$winhost" ]]; then
    # Keep object files outside the installation. Windows clients and the
    # worker are checked together before the directory is made visible.
    engine_options+=(--winhost-sources "$winhost" --winhost-build "$(dirname "$output")/build-winhost"
                     --winhost-jobs "$jobs")
fi
python3 -B tools/lab/engine/build.py "$stage/host" "${engine_options[@]}"
if [[ -n "$xvfb" ]]; then
    install -m 755 "$xvfb" "$stage/host/Xvfb"
fi
if [[ -n "$winhost" ]]; then
    "$stage/host/dawlab-windows" --help >/dev/null
    for part in dawlab-vst2.so dawlab-vst3.so dawlab-wine.exe dawlab-wine.exe.so; do
        [[ -s "$stage/host/$part" ]] || fail "missing Windows host component $part"
    done
fi
python3 -B "$helpers/engine_runtime.py" "$tree" "$stage/host"
python3 -B tools/lab/music/kit.py "$stage/host" "$release/libdaw_lab_octet.a"
python3 -B tools/lab/make_demo.py --bin "$studio/bin" --workspace "$stage/examples/Studio"
python3 -B "$helpers/fixtures.py" "$studio/bin" "$stage"
python3 -B "$helpers/smoke.py" "$stage"
# Cover only the newly staged payload. User copies and exports are mutable.
(
    cd "$stage"
    find bin examples host start.sh -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS
    sha256sum --quiet --strict -c SHA256SUMS
)
mv -Tn "$stage" "$output"
[[ ! -e "$stage" ]] || fail "could not install to $output"
trap - EXIT
printf 'Installed Radour into %s\n' "$output"
