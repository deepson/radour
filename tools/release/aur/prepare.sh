#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
version=$(cat "$here/../../../VERSION")
source=radour-$version-source.tar.gz
archive=$(realpath -e "${1:-$here/../../../dist/$source}")
[[ $(basename "$archive") == "$source" ]]
(cd "$(dirname "$archive")" && sha256sum --strict -c "$source.sha256")
dest=${2:-"$here/../../../dist/aur"}
mkdir -p "$dest"
digest=$(sha256sum "$archive"|cut -d' ' -f1)
sed -e "s/@VERSION@/$version/g" -e "s/@SHA256@/$digest/g" "$here/PKGBUILD.in" > "$dest/PKGBUILD"
bash -n "$dest/PKGBUILD"
if command -v makepkg >/dev/null; then
    (cd "$dest" && makepkg --printsrcinfo > .SRCINFO)
fi
echo "Generated $dest/PKGBUILD for $version"
