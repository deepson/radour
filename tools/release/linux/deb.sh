#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build on the target Debian/Ubuntu distribution to resolve its actual ABI.
set -euo pipefail
kit=$(realpath "$1")
dest=$(realpath -m "$2")
version=$(cat "$kit/RADOUR-VERSION")
[[ $(dpkg --print-architecture) == amd64 && -s /var/lib/dpkg/status ]] ||
    { echo "Build --deb in an amd64 Debian or Ubuntu environment with dpkg-dev" >&2; exit 1; }
cd "$(dirname "$kit")"
pkg=debian/radour
mkdir -p "$pkg"/{DEBIAN,opt,usr/bin,usr/share/applications,usr/share/doc/radour}
cp -a "$kit" "$pkg/opt/"
ln -s /opt/radour/run.sh "$pkg/usr/bin/radour"
cp "$kit/radour.desktop" "$pkg/usr/share/applications/"
cat "$kit/licenses/SOURCE.txt" "$kit/licenses/CREDITS.md" "$kit/licenses/LICENSE" > "$pkg/usr/share/doc/radour/copyright"
cat > debian/control <<EOF
Source: radour
Section: sound
Priority: optional
Maintainer: Radour maintainers <noreply@github.com>

Package: radour
Architecture: amd64
Description: Radour GPUI digital audio workstation
EOF
private="$pkg/opt/radour/GPUI/host/lib"
for f in "$private"/*.so.*; do
    basename "$f" | sed -nE 's/^(.+)\.so\.([0-9]+)$/\1 \2 radour/p'
done > debian/shlibs.local
elf=()
while IFS= read -r -d '' f; do
    if readelf -h "$f" >/dev/null 2>&1; then elf+=("-e$f"); fi
done < <(find "$pkg/opt/radour/GPUI" -type f -print0)
depends=$(dpkg-shlibdeps -O -S"$pkg" -l"$private" -xradour --warnings=0 "${elf[@]}")
depends=${depends#shlibs:Depends=}
[[ $depends == *libc6* && "$depends" != *$'\n'* ]]
cat > "$pkg/DEBIAN/control" <<EOF
Package: radour
Version: $version
Section: sound
Priority: optional
Architecture: amd64
Maintainer: Radour maintainers <noreply@github.com>
Homepage: https://github.com/deepson/radour
Installed-Size: $(du -sk "$pkg/opt"|cut -f1)
Depends: bash, python3, flac, ffmpeg, libjack-jackd2-0 | libjack-0.125, $depends
Recommends: pipewire-jack | jackd2, xvfb, fonts-noto-core, mesa-vulkan-drivers
Description: Radour GPUI digital audio workstation
 Recording, editing, mixing, MIDI and video monitoring with a local audio engine.
EOF
dpkg-deb --root-owner-group -Zxz -z3 --build "$pkg" "$dest"
dpkg-deb --info "$dest"
