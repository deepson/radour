# Releasing Radour from source

**English** · [Русский](RELEASING.ru.md) <!-- languages -->

To move to a new computer, clone the [main repository](https://github.com/deepson/radour) and follow the [Linux build guide](../doc/lab/build-linux.md). You need a recent version of Git that supports the SHA-256 repository format. Internal revision IDs in older test reports refer to the archived development branch. The original Ardour 9.8 base is identified by its upstream SHA-1 `22ed8656c2533e325322ff11831448e5123e0d4b`. Public history starts with a snapshot of the Ardour sources and the changes made for this fork. Caches, the old profile, Wine prefixes, and working sessions are excluded from Git.

## Preparation

1. Review the [roadmap](../ROADMAP.md), [credits](../CREDITS.md), and [distribution terms](../LICENSES/README.md). Record the type of distribution, tested platforms, limitations, and date of the changes.
2. Update `VERSION`, `rust-daw/Cargo.toml`, `Cargo.lock`, the README, version references in the help text, the checks, and `docs/release/<version>.md` (replace the placeholder with the release version). For release 0.4.1, use tag `v0.4.1`, crate version `0.4.1`, and engine ABI 9.8. Keep the session format version unchanged.
3. With cmark-gfm installed, rebuild the local manual using `python3 -B tools/lab/book.py`. Compare the Cargo dependency inventory as described in the [instructions](../LICENSES/README.md). Check the GitHub Actions workflows with actionlint.
4. In a clean clone, run `tools/release/check.sh`, build the application, and run `--smoke`. Document any run that reuses a previous Waf build separately. The manually triggered [Full Linux source build](../.github/workflows/linux.yml) workflow checks the full build cycle on Ubuntu 24.04. For UI changes, repeat the [isolated tests](../tools/lab/engine/AGENTS.md). List outstanding checks explicitly in the release notes.

## Verifying the release candidate

The following commands package the exact contents of HEAD. The archive excludes uncommitted changes. Use the checksum to verify the transferred file. Verify the authenticity of the tag separately.

```bash
git status --short --branch
git diff --check
tools/release/source.sh
version=$(cat VERSION)
(cd dist && sha256sum -c "radour-$version-source.tar.gz.sha256")
dest=$(mktemp -d)
tar -xzf "dist/radour-$version-source.tar.gz" -C "$dest"
(cd "$dest/radour-$version" && tools/release/check.sh --quick && tools/release/build-linux.sh --check)
```

The [source archive audit](../tools/release/audit-source.py) compares the file list against the source tree and detects some potentially unsafe files. Manually review new media, paths, examples, commit history, and rights to the assets. Binary releases require a separate inventory and access to the corresponding source code.

## Publishing as a maintainer

After verifying the selected commit on main, create an annotated tag. Push only the intended tag. Never move a published tag.

```bash
version=$(cat VERSION)
git tag -a "v$version" -m "Radour $version"
git push origin "refs/tags/v$version"
```

The [Radour source release](../.github/workflows/release.yml) workflow verifies the tag, runs a short test suite, checks the archive contents, creates a GitHub prerelease, and attaches the source archive and its SHA-256 checksum. If automation is unavailable, check manually whether the release and its assets are present. If the release is missing, you can create it with GitHub CLI after the local checks pass in a trusted clone with the corresponding tag checked out.

```bash
version=$(cat VERSION)
test "$(git rev-parse HEAD)" = "$(git rev-parse "v$version^{commit}")"
tools/release/source.sh
gh release create "v$version" --verify-tag --prerelease --title "Radour $version" \
  --notes-file "docs/release/$version.md" \
  "dist/radour-$version-source.tar.gz" "dist/radour-$version-source.tar.gz.sha256"
```

Check the public tag and release pages, download the attached archive, and verify the checksum again. For an offline transfer, use `git bundle create radour.bundle main "v$version"` and `git clone -b main radour.bundle radour`. To install dependencies offline, prepare a cache in advance.
