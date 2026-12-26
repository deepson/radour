#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Print a Linux build environment overlay. Does not launch a build or change the host."""
import argparse
import json
import os
from pathlib import Path
import shlex
import sys


SEPARATOR = "\x1f"  # Cargo's CARGO_ENCODED_RUSTFLAGS
NOTICE = ("Prefix maps do not rewrite configured string literals or config_text.cc. "
          "Check the installation prefix and diagnostic copies of compiler flags. "
          "The output contains local paths and flags; keep it private.")


def directory(path):
    path = Path(path).absolute()
    if ".." in path.parts:
        # Interpret symlink/.. using physical parent semantics.
        path = path.resolve()
    if path.exists() and not path.is_dir():
        raise ValueError("A build root is not a directory")
    return path


def mappings(source, build, cargo, target):
    """Cover both the path seen by the driver and the kernel's physical cwd."""
    result = {}
    for folder, replacement in ((source, "src"), (build, "build"), (target, "target"),
                                (cargo / "registry/src", "vendor"), (cargo / "git/checkouts", "git")):
        for path in (folder, folder.resolve()):
            name = str(path)
            if path == path.parent or "=" in name or not name.isprintable():
                raise ValueError("Unsafe prefix map root (/, = or non-printable character)")
            if result.setdefault(name, replacement) != replacement:
                raise ValueError("Conflicting prefix map roots")
    # GCC, Clang and rustc give later mappings priority for nested prefixes.
    return sorted(result.items(), key=lambda pair: (len(pair[0]), pair[0]))


def overlay(source, env, *, build=None, cargo_home=None, target_dir=None):
    """Return only overrides. The caller retains control of its subprocess environment."""
    source = directory(source)
    if not source.is_dir():
        raise ValueError("Source directory not found")
    cargo_home = cargo_home or env.get("CARGO_HOME")
    if not cargo_home:
        raise ValueError("Supply --cargo-home or CARGO_HOME to cover the local Cargo registry")
    cargo = directory(cargo_home)
    target = directory(target_dir or env.get("CARGO_TARGET_DIR") or source / "rust-daw/target")
    roots = mappings(source, directory(build or source / "build"), cargo, target)

    def append_maps(flags, option):
        additions = [f"{option}={old}={new}" for old, new in roots]
        return [flag for flag in flags if flag not in additions] + additions

    changes = {"CARGO_HOME": str(cargo), "CARGO_TARGET_DIR": str(target),
               "CARGO_NET_OFFLINE": "true", "RECONFIGURE": "1"}
    for var in ("CFLAGS", "CXXFLAGS"):
        # Waf Configure.add_os_flags uses shlex.split, including for paths with spaces.
        changes[var] = shlex.join(append_maps(shlex.split(env.get(var, "")), "-ffile-prefix-map"))
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        encoded = env["CARGO_ENCODED_RUSTFLAGS"]
        rust = encoded.split(SEPARATOR) if encoded else []
    else:
        # Plain RUSTFLAGS is whitespace separated, not shell quoted.
        rust = env.get("RUSTFLAGS", "").split()
    changes["CARGO_ENCODED_RUSTFLAGS"] = SEPARATOR.join(append_maps(rust, "--remap-path-prefix"))
    return changes


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--source", "--src", type=Path, default=Path(__file__).absolute().parent.parent.parent.parent,
                        help="repository root (default: this checkout)")
    parser.add_argument("--build", type=Path, help="Waf build root (default: SOURCE/build)")
    parser.add_argument("--cargo-home", type=Path, help="offline Cargo directory (default: CARGO_HOME)")
    parser.add_argument("--target-dir", type=Path, help="Cargo target (default: CARGO_TARGET_DIR or SOURCE/rust-daw/target)")
    parser.add_argument("--format", choices=("json", "sh"), default="json")
    args = parser.parse_args()
    try:
        changes = overlay(args.source, os.environ, build=args.build, cargo_home=args.cargo_home,
                          target_dir=args.target_dir)
    except (OSError, RuntimeError, ValueError) as error:
        parser.error(str(error) if isinstance(error, ValueError) else "Cannot resolve build roots")
    print(NOTICE, file=sys.stderr)
    print("CARGO_ENCODED_RUSTFLAGS takes precedence over Cargo target/config rustflags.", file=sys.stderr)
    if args.format == "json":
        print(json.dumps(changes, indent=2, ensure_ascii=False, sort_keys=True))
    else:
        for name, value in sorted(changes.items()):
            print(f"export {name}={shlex.quote(value)}")


if __name__ == "__main__":
    main()
