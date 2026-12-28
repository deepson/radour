# Releasing Radour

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

1. Build a fresh kit. On Ubuntu run `tools/release/package-linux.sh --deb --with-sources`. Run `bash tools/release/linux/test-installer.sh dist/*.run` with Bubblewrap to test in a disposable /opt. Add `--extract-only` for an unprivileged archive check.
2. Run `tools/release/aur/prepare.sh` after creating the source archive. Review the recipe on clean Arch. Test `--rpm` separately on the target RPM distribution. Capture documentation from the tutorial session with `python3 -B tools/lab/engine/test_cinema.py --gpui local/GPUI --documentation --screens /tmp/radour-en`. Use the English UI for both manuals.
3. Push the reviewed commit to main. Wait for [Linux checks](../.github/workflows/ci.yml) and [Full Linux source build](../.github/workflows/linux.yml) on that exact revision. If packaging did not trigger or the ten-day artifact has expired, dispatch the build manually on main.
4. After verifying contents, rights and availability of matching sources, create a new tag. Keep existing tags intact.

```bash
version=$(cat VERSION)
git tag -a "v$version" -m "Radour $version"
git push origin "refs/tags/v$version"
```

The [release job](../.github/workflows/release.yml) verifies the revision, compares Git archives and checksums, and attaches the packages, Arch recipe and two source archives to the prerelease. Download the assets and verify the checksums. For offline Cargo resolution unpack the dependency archive separately and copy `cargo/vendor` and `cargo/.cargo/config.toml` into the project root as `vendor` and `.cargo/config.toml`. Run the build from the root with `CARGO_NET_OFFLINE=true`.
