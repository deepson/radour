#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
umask 022
root=$(cd "$(dirname "$0")/../.." && pwd -P)
helpers="$root/tools/release/linux"
version=$(cat "$root/VERSION")
name="radour-$version"
kit="$root/local/GPUI"
out="$root/dist"
deb=no rpm=no sources=no
while (( $# )); do
    case "$1" in
        --kit) kit=$(realpath -e "$2"); shift ;;
        --out) out=$(realpath -m "$2"); shift ;;
        --deb) deb=yes ;;
        --rpm) rpm=yes ;;
        --with-sources) sources=yes ;;
        --help|-h)
            echo "Usage: $0 [--kit DIR] [--out DIR] [--deb] [--rpm] [--with-sources]"
            echo 'Use a fresh kit from build-linux.sh. Public releases require --with-sources.'
            exit 0 ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$(uname -sm)" == "Linux x86_64" ]]
mkdir -p "$out"
tmp=$(mktemp -d "$out/.radour-package.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cd "$root"
epoch=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || echo 0)}
export SOURCE_DATE_EPOCH="$epoch"
archive() {
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$epoch" -C "$1" -cf - "$2" |
        xz -T2 -3 > "$3"
}
payload="$name-linux-x86_64.tar.xz"
run="$name-linux-x86_64.run"
products=("$run" "$payload")
stage=()
if [[ $sources == yes ]]; then
    # Vendor into a separate archive. Include the locked resolution for all targets
    # so Cargo can resolve the graph without using either registry or Git.
    mkdir -p "$tmp/cargo/.cargo"
    cargo vendor --locked --versioned-dirs --manifest-path rust-daw/Cargo.toml "$tmp/cargo/vendor" |
        sed 's@^directory = .*@directory = "vendor"@' > "$tmp/cargo/.cargo/config.toml"
    grep -q '^directory = "vendor"$' "$tmp/cargo/.cargo/config.toml"
    mkdir "$tmp/empty"
    (cd "$tmp/cargo"; CARGO_HOME="$tmp/empty" cargo metadata --format-version 1 --offline --locked \
        --config .cargo/config.toml --manifest-path "$root/rust-daw/Cargo.toml" --filter-platform x86_64-unknown-linux-gnu) \
        | python3 -B LICENSES/cargo-inventory.py | diff -u LICENSES/cargo-linux-x86_64.tsv -
    stage+=(--vendor "$tmp/cargo/vendor")
    archive "$tmp" cargo "$tmp/$name-cargo-source.tar.xz"
    products+=("$name-cargo-source.tar.xz")
fi
python3 -B "$helpers/stage.py" "$kit" "$tmp/radour" "${stage[@]}"
archive "$tmp" radour "$tmp/$payload"
sum=$(sha256sum "$tmp/$payload" |cut -d' ' -f1)
size=$(stat -c %s "$tmp/$payload")
sed -e "s/@VERSION@/$version/" -e "s/@SIZE@/$size/" -e "s/@SHA256@/$sum/" \
    "$helpers/installer.sh" > "$tmp/$run"
cat "$tmp/$payload" >> "$tmp/$run"
chmod 755 "$tmp/$run"
bash "$tmp/$run" --check
if [[ $deb == yes ]]; then
    file="radour_${version}_amd64.deb"
    bash "$helpers/deb.sh" "$tmp/radour" "$tmp/$file"
    products+=("$file")
fi
if [[ $rpm == yes ]]; then
    file="radour-$version-1.x86_64.rpm"
    mkdir -p "$tmp/rpmbuild"/{BUILD,RPMS,SPECS,SRPMS,BUILDROOT}
    rpmbuild -bb --define "_tmppath $tmp" --define "_dbpath $tmp/rpm-db" --define "_topdir $tmp/rpmbuild" --define "_sourcedir $tmp" \
        --define "radour_version $version" "$helpers/radour.spec"
    cp "$tmp/rpmbuild/RPMS/x86_64/$file" "$tmp/$file"
    products+=("$file")
fi
for file in "${products[@]}"; do
    [[ ! -e "$out/$file" && ! -L "$out/$file" && ! -e "$out/$file.sha256" && ! -L "$out/$file.sha256" ]] \
        || { echo "Use a fresh output directory. Already present: $file" >&2; exit 1; }
    (cd "$tmp"; sha256sum "$file" > "$file.sha256")
done
for file in "${products[@]}"; do
    mv -n "$tmp/$file" "$tmp/$file.sha256" "$out/"
    (cd "$out"; sha256sum -c "$file.sha256")
done
echo "Packages ready in $out"
