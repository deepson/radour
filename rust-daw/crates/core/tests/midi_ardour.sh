#!/bin/sh
# From the repository root, after building the midi_roll example.
set -eu
roll=${1:?path to midi_roll}
archive=${2:?path to Ardour build/libs/evoral/libsmf.a}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp"
unset DISPLAY WAYLAND_DISPLAY
sed -n '/^static Temporal::Beats$/,/^}$/p' libs/ardour/quantize.cc > "$tmp/swing.inc"
c++ -std=c++17 -DCOMPILER_INT128_SUPPORT -Ilibs/temporal -Ilibs/pbd -Ilibs/evoral/libsmf \
    -I"$tmp" rust-daw/crates/core/tests/midi_ardour.cc "$archive" \
    $(pkg-config --cflags --libs glib-2.0) -o "$tmp/reader"

compare_smf() {
    "$tmp/reader" "$1" > "$tmp/native"
    "$roll" dump "$1" > "$tmp/rust"
    diff -u "$tmp/native" "$tmp/rust"
}

src="$tmp/in.mid"
"$roll" demo "$src"
compare_smf "$src"
"$roll" copy "$src" "$tmp/copy.mid"
cmp "$src" "$tmp/copy.mid"
if "$roll" set "$src" "$src" 0 1 400 240 3 65 96 10 2>"$tmp/error"; then
    echo "unexpected overwrite" >&2
    exit 1
fi
cmp "$src" "$tmp/copy.mid"
"$roll" set "$src" "$tmp/note.mid" 0 1 400 240 3 65 96 10
"$roll" tempo "$tmp/note.mid" "$tmp/tempo.mid" 1920 600000
compare_smf "$tmp/tempo.mid"
grep -qx '1 400 934160' "$tmp/rust"
grep -qx '1 640 83410a' "$tmp/rust"
grep -qx 'tempo 1920 600000' "$tmp/rust"

for swing in -75 0 75 100 250; do
    for strength in 50 100; do
        out="$tmp/grid-$swing-$strength.mid"
        "$roll" quantize "$src" "$out" 1 480 "$swing" "$strength"
        compare_smf "$out"
        "$tmp/reader" "$src" "$swing" "$strength" > "$tmp/expected"
        "$roll" show "$out" > "$tmp/show"
        awk '$1 ~ /^[0-9]+$/ && $2 == 1 && NF == 8 { print $3 }' "$tmp/show" > "$tmp/actual"
        test "$(wc -l < "$tmp/actual")" -eq 5
        diff -u "$tmp/expected" "$tmp/actual"
    done
done
echo 'OK: 12 SMF comparisons, 50 quantized attacks, copy and overwrite guard'

# Same channel on two tracks, overlapping notes and an unknown meta event.
src="$tmp/keys.mid"
"$roll" pedal-demo "$src"
compare_smf "$src"
"$roll" perform "$src" "$tmp/group.mid" 0 2 0 80 40 120 127
compare_smf "$tmp/group.mid"
grep -qx '0 0 923c28' "$tmp/native"
grep -qx '0 10 923c3c' "$tmp/native"
grep -qx '0 10 92433c' "$tmp/native"
grep -qx '0 40 923c78' "$tmp/native"
grep -qx '0 80 b24007' "$tmp/native"
grep -qx '0 30 ff70031380ff' "$tmp/native"
grep -qx '1 0 b24064' "$tmp/native"
"$roll" velocity "$src" "$tmp/dynamics.mid" 0 2 0 80 40 120
compare_smf "$tmp/dynamics.mid"
"$roll" pedal "$tmp/dynamics.mid" "$tmp/split.mid" 0 2 0 80 127
cmp "$tmp/group.mid" "$tmp/split.mid"
for end in 50 120 240; do
    "$roll" pedal "$src" "$tmp/tail-$end.mid" 0 2 20 "$end" 64
    compare_smf "$tmp/tail-$end.mid"
    awk '$1 == 0 && $2 == 20 {print $3}' "$tmp/native" > "$tmp/order"
    printf 'b24040\n823c1e\nb20150\n' > "$tmp/expected"
    diff -u "$tmp/expected" "$tmp/order"
    if test "$end" -ge 120; then
        awk -v end="$end" '$1 == 0 && $2 == end {print $3}' "$tmp/native" > "$tmp/order"
        printf 'b24007\nff2f00\n' > "$tmp/expected"
        diff -u "$tmp/expected" "$tmp/order"
    fi
done
"$roll" velocity "$src" "$tmp/attacks.mid" 0 2 10 40 77 110
compare_smf "$tmp/attacks.mid"
grep -qx '0 0 923c37' "$tmp/native"
grep -qx '0 10 923c4d' "$tmp/native"
grep -qx '0 10 92434d' "$tmp/native"
grep -qx '0 40 923c5a' "$tmp/native"
echo 'OK: 7 expression SMF comparisons, same-tick order, EOT and combined edit'
