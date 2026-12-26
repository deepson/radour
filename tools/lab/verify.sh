#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Run after build.sh. No GUI, no access to the user's Ardour sessions.
set -euo pipefail
cd "$(dirname "$0")/../.."
probe="$(mktemp -d)"
trap 'rm -rf -- "$probe"' EXIT
studio="${PREFIX:-$PWD/local/Studio}"
if [[ -z "${PREFIX:-}" && ! -x "$studio/start.sh" ]]; then studio="$PWD/../Studio"; fi
[[ -x "$studio/start.sh" && -e build/c4che/_cache.py ]] || { echo 'Сначала выполните tools/lab/build.sh' >&2; exit 1; }
"${CXX:-c++}" -std=c++17 -O1 -Wall -Wextra -Werror -Igtk2_ardour tools/lab/test_follow.cc -o "$probe/follow"
"$probe/follow"
tools/lab/test_cuebook.sh
python3 -B tools/lab/test_actions.py --integrated
if [[ "$(uname -s)" == Linux ]]; then
    read -r -a glib_flags <<< "$(pkg-config --cflags --libs glib-2.0)"
    "${CXX:-c++}" -std=c++17 -Wall -Wextra -Werror -Igtk2_ardour -Ilibs/ardour -DDAWLAB_INSTALLER_TEST \
        gtk2_ardour/lab_installer.cc libs/ardour/lab_plugin_policy.cc "${glib_flags[@]}" -o "$probe/installer"
    mkdir "$probe/installer-home"
    HOME="$probe/installer-home" XDG_CONFIG_HOME="$probe/installer-home" "$probe/installer" "$probe/installer-home"
    python3 -B tools/lab/distribution/test_installer.py
    python3 -B tools/lab/distribution/test_named_prefix.py
    python3 -B tools/lab/distribution/test_compat_check.py
    python3 -IB tools/lab/distribution/test_graphics.py
    python3 -B tools/lab/distribution/test_groups.py
    python3 -B tools/lab/distribution/rt_check_test.py
    python3 -B tools/lab/test_playlist_edits.py --regions 96
    python3 -B tools/lab/test_plugin_policy.py
    python3 -B tools/lab/test_plugin_dialog.py
    python3 -B tools/lab/test_plugin_guard.py --ardour
fi
"${CXX:-c++}" -std=c++17 -Igtk2_ardour rust-daw/crates/cues/tests/bridge.cc rust-daw/target/release/libdaw_cues.a -ldl -lpthread -lm -o "$probe/bridge"
"$probe/bridge" rust-daw/crates/cues/tests/dialogue.ass
read -r -a sigc_flags <<< "$(pkg-config --cflags --libs sigc++-2.0)"
"${CXX:-c++}" -std=c++17 -O1 -Wall -Wextra -Igtk2_ardour tools/lab/test_region_event.cc "${sigc_flags[@]}" -o "$probe/region_event"
"$probe/region_event"
python3 tools/lab/test_dub_canvas.py
python3 -B tools/lab/test_dub_takes.py
python3 -B tools/lab/test_layer_order.py
python3 -B tools/lab/test_timepos.py
python3 -B tools/lab/test_fade_event_cache.py
python3 -B tools/lab/perf/test_source_fixture.py
python3 -B tools/lab/perf/export_start_test.py
python3 -B tools/lab/perf/test_gtk_stop.py
python3 -B tools/lab/perf/test_gtk_stop_series.py
python3 -B tools/lab/perf/test_region_phases.py
python3 -B tools/lab/perf/test_pending_phases.py
python3 -B tools/lab/perf/gtk_stop_report.py --self-test
python3 -B tools/lab/perf/gtk_stop_report.py tools/lab/perf/gtk_stop_baseline.csv tools/lab/perf/gtk_stop_optimized.csv >/dev/null
python3 -B tools/lab/perf/gtk_stop_report.py tools/lab/perf/gtk_stop_baseline.csv tools/lab/perf/gtk_stop_timepos.csv >/dev/null
python3 -B tools/lab/perf/gtk_stop_report.py tools/lab/perf/gtk_stop_timepos.csv tools/lab/perf/gtk_stop_fades.csv --regions 10 1000 10000 >/dev/null
python3 -B tools/lab/perf/gtk_stop_report.py tools/lab/perf/gtk_stop_fades.csv tools/lab/perf/gtk_stop_fades_installed.csv --regions 10000 >/dev/null
python3 -B tools/lab/perf/gtk_stop_report.py tools/lab/perf/gtk_stop_intermediate.csv tools/lab/perf/gtk_stop_optimized.csv >/dev/null
python3 -B tools/lab/perf/gtk_stop_report.py tools/lab/perf/gtk_stop_small_before.csv tools/lab/perf/gtk_stop_small_after.csv >/dev/null
python3 tools/lab/test_dub_gain.py
python3 tools/lab/test_subtitle_history.py
python3 tools/lab/test_midnam_shutdown.py
python3 tools/lab/test_mcp_cues.py
python3 -B tools/lab/test_mcp_snapshot.py
python3 tools/lab/monitor/test_monitor.py
python3 -B tools/lab/monitor/test_seek_csv.py
pcm_args=(--studio-bin "$studio/bin")
if [[ -n "${PCM_ARTIFACTS:-}" ]]; then pcm_args+=(--keep-under "$PCM_ARTIFACTS"); fi
python3 -B tools/lab/test_pcm.py "${pcm_args[@]}"
(
    cd rust-daw
    cargo fmt --all -- --check
    cargo test --workspace --locked
    cargo clippy --workspace --all-targets --locked -- -D warnings
    python3 tools/verify.py
    if [[ "${EXTRA:-0}" == 1 ]]; then
        cargo build --workspace --locked
        python3 tools/verify.py --bin "${CARGO_TARGET_DIR:-target}/debug"
        ./crates/browser/build.sh "$probe/BrowserLab/index.html"
        node crates/browser/smoke.mjs "$probe/BrowserLab/index.html"
    fi
)
echo 'DAW Lab · OK'
