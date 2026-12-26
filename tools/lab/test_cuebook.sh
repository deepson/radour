#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# No display, Gtk::Main loop, device, Ardour session or writable build needed.
set -euo pipefail
cd "$(dirname "$0")/../.."
probe="$(mktemp -d)"
trap 'rm -rf -- "$probe"' EXIT
build="${1:-build}"
rust="${2:-$build/../rust-daw/target/release/libdaw_cues.a}"
flags=(-std=c++17 -O1 -Wall -Wextra -Werror -Igtk2_ardour)
run_test() {
    env -i HOME="$probe" LC_ALL=C.UTF-8 G_DEBUG=fatal-warnings LD_LIBRARY_PATH="$probe" "$probe/$1"
}

"${CXX:-c++}" "${flags[@]}" tools/lab/test_navigation.cc -o "$probe/navigation"
run_test navigation
read -r -a glib <<< "$(pkg-config --cflags --libs glib-2.0)"
"${CXX:-c++}" "${flags[@]}" tools/lab/test_cuebook.cc "${glib[@]}" -o "$probe/cuebook"
run_test cuebook
[[ "$build" != --core ]] || exit 0

# Some uninstalled Waf builds have no SONAME symlinks.
for lib in "$build"/libs/tk/{ytk,ytkmm,ydk,ydkmm,ydk-pixbuf,ztk,ztkmm}/lib*.so; do
    soname="$(LC_ALL=C readelf -d "$lib" | sed -n 's/.*(SONAME).*\[\(.*\)\].*/\1/p')"
    ln -s "$(realpath "$lib")" "$probe/$soname"
done
for dir in libs/tk/*; do flags+=("-I$dir"); done
read -r -a gtk <<< "$(pkg-config --cflags --libs pangomm-1.4 giomm-2.4)"
"${CXX:-c++}" "${flags[@]}" -Wno-deprecated-declarations -Wno-deprecated-copy \
    tools/lab/test_cue_page.cc -Wl,-rpath-link,"$probe" \
    "$build/libs/tk/ytkmm/libytkmm.so" "$build/libs/tk/ytk/libytk.so" \
    "${gtk[@]}" "$rust" -ldl -lpthread -lm -o "$probe/page"
run_test page
