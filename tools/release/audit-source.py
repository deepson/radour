# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate a generated source tarball against the Git tree, without extraction."""
import re
import subprocess
import sys
import tarfile
from pathlib import PurePosixPath

archive, root = sys.argv[1:]
expected = set(subprocess.check_output(
    ["git", "ls-tree", "-r", "--name-only", "-z", "HEAD"]).decode().split("\0")[:-1])
required = {"VERSION", "README.md", "AGENTS.md", "CREDITS.md", "LICENSE", "COPYING",
            "LICENSES/README.md", "LICENSES/cargo-linux-x86_64.tsv", "ROADMAP.md",
            "rust-daw/Cargo.lock", "rust-daw/vendor/gpui_platform_linux/Cargo.toml",
            "tools/release/build-linux.sh", "libs/ardour/session.cc", "install.sh", "tools/release/package-linux.sh", "waf", "wscript",
            "rust-daw/upstream/filmcraft/NOTICE", "tools/lab/winhost/COPYING"}
# Reviewed upstream test projects and two synthetic routing fixtures.
fixtures = {
    "libs/ardour/test/data/sessions/rec_enabled/rec_enabled.ardour",
    "libs/ardour/test/profiling/sessions/0tracks/0tracks.ardour",
    "libs/ardour/test/profiling/sessions/1region/1region.ardour",
    "libs/ardour/test/profiling/sessions/32tracks/32tracks.ardour",
    "libs/pbd/test/TestSession.ardour",
    "tools/lab/distribution/plan_for_session/demo/dub.ardour",
    "tools/lab/distribution/plan_for_session/demo/edit.ardour",
}
seen = set()
private = re.compile(rb"-----BEGIN (?:OPENSSH |RSA |EC |DSA |ENCRYPTED )?PRIVATE KEY-----"
                     rb"|gh[pors]_[a-zA-Z0-9]{28,}|github_pat_[a-zA-Z0-9_]{30,}"
                     rb"|AKIA[A-Z0-9]{16}|/home/[^/\s]+/(?:Documents/Codex/|\.codex/worktrees/)")
with tarfile.open(archive, "r|gz") as tar:
    for member in tar:
        path = PurePosixPath(member.name).relative_to(root)
        name = path.as_posix()
        if ".." in path.parts or set(path.parts) & {".git", ".wine", "drive_c", ".ssh"}:
            raise SystemExit(f"unsafe path: {name}")
        if member.isdir():
            continue
        if not member.isfile() or name in seen or name not in expected:
            raise SystemExit(f"unexpected entry: {name}")
        if (path.parts[0] in {"build", "dist", "local", "exports", "target"}
                or name.startswith("rust-daw/target/") or path.name in {".env", "user.reg"}
                or (path.suffix.lower() == ".ardour" and name not in fixtures)
                or path.suffix.lower() in {".exe", ".dll", ".so", ".pfx", ".key", ".msi",
                                          ".sqlite", ".sqlite3", ".pem", ".bundle"}):
            raise SystemExit(f"review private or binary content: {name}")
        if name in {"waf", "run.sh", "install.sh", "tools/release/package-linux.sh", "tools/release/build-linux.sh", "tools/release/check.sh"}:
            if not member.mode & 0o111:
                raise SystemExit(f"missing executable bit: {name}")
        data = tar.extractfile(member).read()
        if data.startswith((b"\x7fELF", b"MZ\x90\x00")) or private.search(data):
            raise SystemExit(f"review file: {name}")
        seen.add(name)
missing = (expected | required) - seen
if missing:
    raise SystemExit("missing source: " + repr(sorted(missing)[:10]))
print(f"Verified {len(seen)} Git files in {root}")
