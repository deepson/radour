#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Use only in a clean, isolated filesystem. Never install to the test host.
set -euo pipefail
installer=$(realpath -e "$1")
version=$(cat "$(dirname "$0")/../../../VERSION")
temp=$(mktemp -d)
trap 'rm -rf -- "$temp"' EXIT
bash "$installer" --check
tail -c +1 "$installer" > "$temp/bad.run"
truncate -s -1 "$temp/bad.run"
if bash "$temp/bad.run" --check; then echo 'Damaged payload accepted' >&2; exit 1; fi
bash "$installer" --extract "$temp/Без прав"
if bash "$installer" --extract "$temp/Без прав"; then exit 1; fi
[[ $("$temp/Без прав/radour/run.sh" --version) == "Radour $version" ]]
[[ ! -e "$temp/Без прав/radour/GPUI/exports" ]]
echo "PASS checksum, corruption, extraction to a new directory and version"
if [[ ${2:-} == --extract-only ]]; then exit 0; fi
# Inside the namespace even /opt and /usr/local are temporary, /usr is read-only.
bwrap --unshare-all --uid 0 --gid 0 --die-with-parent --clearenv \
    --ro-bind /usr /usr --ro-bind /etc /etc --symlink usr/bin /bin \
    --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --tmpfs /opt --tmpfs /usr/local --tmpfs /tmp --dev /dev --proc /proc \
    --setenv HOME /tmp --setenv PATH /usr/local/bin:/usr/bin:/bin \
    --setenv VERSION "$version" --ro-bind "$installer" /radour.run \
    -- bash -euo pipefail -c '
        mkdir /opt/radour
        touch /opt/radour/foreign
        if bash /radour.run; then exit 1; fi
        test -f /opt/radour/foreign
        unlink /opt/radour/foreign
        rmdir /opt/radour
        bash /radour.run
        test "$(radour --version)" = "Radour $VERSION"
        test -r /usr/local/share/applications/radour.desktop
        touch /opt/radour/unknown
        if bash /radour.run --remove; then exit 1; fi
        test -f /opt/radour/unknown
        unlink /opt/radour/unknown
        bash /radour.run --install
        mkdir -p /tmp/.local/share/radour/exports
        touch /tmp/.local/share/radour/exports/test
        bash /radour.run --remove
        test -e /tmp/.local/share/radour/exports/test
        test ! -e /opt/radour
        test ! -L /usr/local/bin/radour
        test ! -L /usr/local/share/applications/radour.desktop'
echo "PASS isolated /opt installation, foreign files, upgrade and removal"
