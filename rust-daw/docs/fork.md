# How the Ardour 9.8 fork was created

**English** · [Русский](fork.ru.md) <!-- languages -->

These instructions apply to the original GPUI 0.2 package. If you already have the Git project, the [instructions in the repository root](../../README.md) are sufficient. To verify the original baseline, run `git rev-parse 9.8^{commit}` and `git fsck`. The IMPORT-705b27c.sha256 file applies only to the initial import. The Rust files have changed since then.

## Restoring the tree from the standalone 0.2 package

The `--git` option is more convenient for development. It restores the actual Ardour 9.8 commit and stages the DAW Lab source files under `rust-daw/`. You can commit your first change directly on top of the original version. The script runs offline, makes no commits on your behalf and publishes nothing.

## Running the script

Run the following commands from the DAW Lab directory containing the [script](../tools/prepare_fork.py) and the [upstream directory](../upstream/). On Linux, you need Python 3.9 or later. To restore the history, you also need Git with support for SHA-1, `--object-format` and `--initial-branch`. All Python modules are part of the standard library. Allow about 400 MB of free space for the working tree and local Git objects, plus extra space if you plan to build the applications.

```sh
python3 tools/prepare_fork.py --git ../daw-lab-fork
cd ../daw-lab-fork
git describe HEAD
git status --short
git diff --cached --stat
git fsck --strict
```

The command `git describe HEAD` should return `9.8`. Only new files under `rust-daw/` should be staged. The branch is named `daw-lab`. The original Ardour files remain at the root. The [log of the first port](port.md) shows how to compare a C++ function with its direct Rust port.

To browse the source or work without Git, run this single command from the **original** package.

```sh
python3 tools/prepare_fork.py ../daw-lab-tree
```

In this mode, the script adds `libs/ardour/revision.cc` with the values 9.8 and 2026-08-19 in the format specified by [wscript](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/wscript#L294-L322). Without Git, the build system [reads the version from this file](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/wscript#L173-L199). With Git, the normal Ardour build process creates it.

The destination directory must be **new** and its parent must exist. The script rejects existing directories, even empty ones, and symbolic links. A checksum mismatch stops the script before it creates the destination. An I/O failure during a write may leave a partially populated directory on disk. The script deletes nothing. Use a new name to try again.

## Contents of the tree

| Path | Purpose |
|---|---|
| `wscript`, `waf`, `libs/`, `gtk2_ardour/`, `share/` and the remaining original files | All 6453 tracked Ardour 9.8 files with their original contents and executable bits. These include Ardour’s original images, sample media and test data |
| `COPYING` | Ardour’s original license and plugin clarification. Licenses in subdirectories are also preserved |
| `rust-daw/Cargo.toml`, `rust-daw/Cargo.lock`, `rust-daw/crates/` | Current Rust sources and pinned dependency versions |
| `rust-daw/COPYING`, `rust-daw/upstream/ardour-source/`, `rust-daw/docs/` | Terms for the new work, [provenance notices](../upstream/ardour-source/NOTICE.md) and documentation |
| `rust-daw/SOURCE-MANIFEST.sha256` | SHA-256 of each DAW Lab file copied during setup |

The script takes a snapshot of the Rust files in the current package when it runs. It selects text source files, manifests, scripts, licenses and text examples. It omits the `bin/`, `target/` and `.git/` directories, user recordings, videos and the original `tar.gz` archive when copying files into `rust-daw/`. Demos may require separate binary examples from the DAW Lab distribution. To repeat the setup, use the external package containing the archive. Verify the Rust snapshot checksums before making your own changes.

```sh
cd rust-daw
sha256sum -c SOURCE-MANIFEST.sha256
```

## Two build systems

Build **Ardour** from the root with Waf. You need a C++ compiler and the appropriate system dependencies. Preparing the tree does not start a build or installation. Follow the [Ardour developers’ instructions](https://ardour.org/development.html) for your target system.

Build **DAW Lab** separately in `rust-daw/` with Cargo. To check the project, run `cargo metadata --locked --no-deps --format-version 1`. With a populated dependency cache, you can run commands such as `cargo test --locked --offline -p daw-lab-core` and `cargo build --locked --offline -p daw-lab`. Without a cache, the first build requires dependency sources and system libraries. The offline procedure described here covers setting up the source tree.

The two parts already share the fader algorithm. The port is in `rust-daw/crates/core/src/ardour.rs` and the original is in `libs/pbd/pbd/control_math.h`. Waf does not yet build Rust, and the GPUI application does not link against the full libardour engine. The state of the tree alone does not establish full project or plugin compatibility.

## Continuing the original Git history

The `--git` option restores a shallow repository with a depth of one. The commit retains the original tree, author, date, message and reference to the parent commit. The package omits the parent object itself and earlier revisions. The script also restores the original annotated tag 9.8. Make subsequent commits as usual on the `daw-lab` branch.

After reviewing the changes, you can make your first local commit from the root of the restored tree.

```sh
git diff --cached --stat
git commit -m "Add DAW Lab Rust workspace and port Ardour fader controls"
git log --oneline -2
```

The script sets `upstream` to the [Ardour mirror on GitHub](https://github.com/Ardour/ardour) [listed by the project itself](https://ardour.org/development.html). Fetching earlier revisions is a separate network operation. If you have access to the full repository, the following commands [remove the shallow history limit](https://git-scm.com/docs/git-fetch).

```sh
git remote -v
git fetch --unshallow upstream
git rev-parse --is-shallow-repository
git branch --remotes
git log --oneline -- libs/pbd/pbd/control_math.h
```

After the fetch, the shallow repository check should return `false`. For subsequent updates, `git fetch upstream --tags` is sufficient. Use `git diff` to compare a specific new version with 9.8 for the files you are interested in. When porting changes to Rust, record the source revision and check that the behavior matches. For independent development, you can add your own server as a separate remote named `origin`. These steps do not publish anything upstream or configure your own server. The [license review](heritage.md) covers release terms and the upstream contribution policy.

## Verifying provenance

| Object | Verified value |
|---|---|
| Base version | [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b) |
| Git commit | `22ed8656c2533e325322ff11831448e5123e0d4b` |
| Git tree | `55937e8b434678f3185c02ba534bc8143891dd6f` |
| Tag object for 9.8 | `059c95883d8158b03f632056ba36e5c7de91ef28` |
| Archive SHA-256 | `76c40e0e641602926ee3242466176c1d88e13959649de8d9f434878bba523d7b` |

Before packaging, we verified the tag and commit and confirmed that the original working tree was clean, with no untracked files. The [original .gitattributes](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/.gitattributes) sets [export-ignore](https://git-scm.com/docs/gitattributes) for almost the entire tree. A standard `git archive` excludes the sources and continues to do so even after you add `rust-daw/`. The full archive uses the list of tracked files. See also the original [README-GITHUB.txt](../upstream/ardour-source/README-GITHUB.txt).

The original 0.2 package contains an archive of the tree, the contents of the commit and tag objects, and a list of SHA-256 checksums. In Git, this data is already in the history. For an independent check, go to the `upstream/` directory and run `sha256sum -c ardour-9.8.sha256`. The script compares the bytes against hashes embedded in its code. Checksums detect data corruption. The authenticity of the publisher’s signature was not verified.

### Reproducing the Ardour archive

Run the commands in a clean Git working tree at tag 9.8 on Linux. Use a new output directory. To reproduce the same bytes, we used GNU tar 1.35 and gzip 1.15 with fixed timestamps, permissions, ownership and input file order, and omitted the original filename metadata from gzip. Other compression implementations may produce a different archive hash even when the Git tree matches.

```bash
set -euo pipefail
test "$(git rev-parse HEAD)" = 22ed8656c2533e325322ff11831448e5123e0d4b
test "$(git rev-parse '9.8^{commit}')" = "$(git rev-parse HEAD)"
test -z "$(git status --porcelain --untracked-files=all)"
out="$(mktemp -d)"
git ls-files -z |
  LC_ALL=C tar --create --format=gnu --file=- --mtime=@1787196664 \
    --owner=0 --group=0 --numeric-owner --mode='u=rwX,go=rX' \
    --transform='s@^@ardour-9.8/@' --no-recursion --null -T - |
  gzip -n -9 > "$out/ardour-9.8.tar.gz"
git cat-file commit HEAD > "$out/ardour-9.8.commit"
git cat-file tag 9.8 > "$out/ardour-9.8.tag"
cd "$out"
sha256sum ardour-9.8.tar.gz ardour-9.8.commit ardour-9.8.tag
pwd
```

### Checks performed on this machine

- Two independent packaging runs produced the same SHA-256. The contents and executable bits of all 6453 extracted files matched the Git objects.
- We ran both setup modes in separate test directories. In Git mode, `git fsck --strict` passed and the tree, commit and tag hashes matched. The only change from 9.8 was the addition of the `rust-daw/` tree.
- Without Git, the version reader in the original `wscript` returned 9.8 and 2026-08-19. The Rust checksum lists matched for the same input snapshot.
- Cargo found all five workspace packages in the restored `rust-daw/` directory. With a local dependency cache, `cargo test --locked --offline -p daw-lab-core` passed 21 of 21 tests, including five fader port tests and eight channel mapping checks. We verified the SHA-256 checksums of the source files after the tests.
- The script rejected attempts to write to an existing directory, use a dangling symlink as the destination or substitute a corrupted archive.
- These checks did not include fetching the full history or building the entire Ardour source tree.
