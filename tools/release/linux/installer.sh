#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# The package builder replaces the two tokens below, then appends the archive.
set -euo pipefail
export PATH=/usr/bin:/bin
unset TAR_OPTIONS XZ_DEFAULTS XZ_OPT
umask 022
size=@SIZE@
digest=@SHA256@
version=@VERSION@
self=$(realpath -- "$0")
app=/opt/radour
link=/usr/local/bin/radour
menu=/usr/local/share/applications/radour.desktop
fail() { printf 'Radour — %s\n' "$*" >&2; exit 1; }
payload() { tail -c "$size" -- "$self"; }
verify() {
    [[ "$(payload | sha256sum | cut -d' ' -f1)" == "$digest" ]] || fail "Damaged payload. Download again."
}
extract() {
    payload | tar --no-same-owner --no-same-permissions -xJf - -C "$1"
    (cd "$1/radour" && sha256sum --strict --quiet -c MANIFEST.sha256)
    [[ $(cat "$1/radour/RADOUR-VERSION") == "$version" ]] || fail "Version mismatch"
}
usage() {
    printf '%s\n' "Radour $version · Linux x86-64" \
        '  bash installer.run --check         Verify the embedded archive' \
        '  bash installer.run --extract DIR   Unpack to a new directory without privileges' \
        '  sudo bash installer.run            Install or update /opt/radour' \
        '  sudo bash installer.run --remove   Remove an unchanged .run installation' \
        'Verify the separate SHA-256 file before running this installer.'
}
mode=${1:---install}
case "$mode" in
    --help|-h) usage; exit 0 ;;
    --check) verify; echo "Radour $version payload OK"; exit 0 ;;
    --extract)
        [[ $# == 2 && -n "$2" ]] || fail 'Specify a new directory'
        verify
        mkdir -- "$2"
        extract "$(realpath -- "$2")"
        echo "Extracted to $2/radour"
        exit 0 ;;
    --install|--remove) (( $# <= 1 )) || fail 'Unexpected arguments' ;;
    *) usage; exit 2 ;;
esac
[[ $EUID == 0 ]] || fail 'Use sudo bash installer.run to install, or --extract DIR without root.'
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'Requires Linux x86-64'
verify
mkdir -p /opt
exec 8</opt
flock -n 8 || fail 'Another installer is using /opt'
# Never adopt another package, a directory with user additions or a foreign link.
for item in "$link" "$menu"; do
    target="$app/run.sh"
    [[ $item != "$menu" ]] || target="$app/radour.desktop"
    if [[ -e "$item" || -L "$item" ]]; then
        [[ -L "$item" && $(readlink -- "$item") == "$target" ]] || fail "$item already exists"
    fi
done
[[ ! -L "$app" ]] || fail "$app is a symlink"
if [[ -e "$app" ]]; then
    [[ -d "$app" && -f "$app/.run-installed" && -f "$app/MANIFEST.sha256" ]] || fail 'Another installation owns /opt/radour'
    (
        cd "$app"
        [[ -z "$(find . ! -type f ! -type d -print -quit)" ]] || exit 1
        sha256sum --strict --quiet -c MANIFEST.sha256 || exit 1
        # Reject untracked files even if none of the package files changed.
        find . -type f ! -path './MANIFEST.sha256' ! -path './.run-installed' -printf '%P\0' |
            LC_ALL=C sort -z | xargs -0 sha256sum | cmp - MANIFEST.sha256
    ) || fail 'Installation modified. Back it up and inspect /opt/radour first.'
fi
if [[ $mode == --remove ]]; then
    [[ -d "$app" ]] || fail 'No .run installation found'
    for item in "$link" "$menu"; do
        if [[ -L "$item" ]]; then unlink "$item"; fi
    done
    rm -rf --one-file-system -- "$app"
    echo 'Removed Radour. Your profile and sessions are unchanged.'
    exit 0
fi
stage=$(mktemp -d /opt/.radour.XXXXXXXX)
finished=0
rollback() {
    if [[ $finished == 0 ]]; then
        if [[ -e "$stage/new-menu" && -L "$menu" ]]; then unlink "$menu"; fi
        if [[ -e "$stage/new-link" && -L "$link" ]]; then unlink "$link"; fi
        if [[ -e "$stage/swapping" && ! -e "$stage/radour" && -d "$app" ]]; then
            mv -T -- "$app" "$stage/radour"
        fi
        if [[ -d "$stage/previous" ]]; then mv -T -- "$stage/previous" "$app"; fi
    fi
    rm -rf --one-file-system -- "$stage"
}
trap rollback EXIT
extract "$stage"
touch "$stage/radour/.run-installed"
mkdir -p "$(dirname "$link")" "$(dirname "$menu")"
touch "$stage/swapping"
if [[ -d "$app" ]]; then mv -T -- "$app" "$stage/previous"; fi
mv -T -- "$stage/radour" "$app"
if [[ ! -L "$link" ]]; then touch "$stage/new-link"; ln -s "$app/run.sh" "$link"; fi
if [[ ! -L "$menu" ]]; then touch "$stage/new-menu"; ln -s "$app/radour.desktop" "$menu"; fi
finished=1
echo "Radour $version installed. Run radour from your own account."
exit 0
