#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# No display, Gtk::Main loop, device, Ardour session or writable build needed.
set -euo pipefail
cd "$(dirname "$0")/../.."
probe="$(mktemp -d)"
trap 'rm -rf -- "$probe"' EXIT
flags=(-std=c++17 -O1 -Wall -Wextra -Werror -Ilibs/ardour)
run_test() {
    env -i HOME="$probe" LC_ALL=C.UTF-8 G_DEBUG=fatal-warnings LD_LIBRARY_PATH="$probe" "$probe/$1"
}

"${CXX:-c++}" "${flags[@]}" tools/lab/test_navigation.cc -o "$probe/navigation"
run_test navigation
read -r -a glib <<< "$(pkg-config --cflags --libs glib-2.0)"
"${CXX:-c++}" "${flags[@]}" tools/lab/test_cuebook.cc "${glib[@]}" -o "$probe/cuebook"
run_test cuebook
