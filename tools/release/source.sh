#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Package exactly HEAD, ignoring working files and local build artifacts.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ $(git rev-parse --show-toplevel) == "$PWD" ]]
version=$(git show HEAD:VERSION)
[[ "$version" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]
if [[ -n ${GITHUB_REF_NAME:-} && ${GITHUB_REF_TYPE:-} == tag ]]; then
    test "$GITHUB_REF_NAME" = "v$version"
    test "$(git rev-parse HEAD)" = "$(git rev-parse --verify "${GITHUB_SHA}^{commit}")"
fi
dest=${1:-dist}
mkdir -p "$dest"
temp=$(mktemp -d "$dest/.radour.XXXXXXXX")
trap 'rm -rf -- "$temp"' EXIT
base="radour-$version"
name="$base-source.tar.gz"
git archive --format=tar --prefix="$base/" HEAD | gzip -n -9 > "$temp/$name"
python3 -B tools/release/audit-source.py "$temp/$name" "$base"
(cd "$temp" && sha256sum "$name" > "$name.sha256" && sha256sum -c "$name.sha256")
mv "$temp/$name" "$temp/$name.sha256" "$dest/"
cat "$dest/$name.sha256"
