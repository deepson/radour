"""Run desktop's production UI model tests without GPUI, a display or audio."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    desktop = Path(__file__).resolve().parents[1]
    core = desktop.parent / "core"
    with tempfile.TemporaryDirectory(prefix="daw-lab-layout-") as tmp:
        root = Path(tmp)
        home = root / "home"
        home.mkdir()
        # The workspace default members pull in both GPUI and the audio drivers.
        # Only the temporary harness gets a new manifest and a pruned lockfile.
        shutil.copyfile(desktop.parents[1] / "Cargo.lock", root / "Cargo.lock")
        (root / "Cargo.toml").write_text(
            f"""[workspace]
[package]
name = "desktop-headless"
version = "0.1.0"
edition = "2024"
publish = false
[dependencies]
daw-lab-core = {{ path = {json.dumps(str(core), ensure_ascii=False)} }}
serde_json = "1"
tempfile = "3"
[lib]
path = "lib.rs"
[profile.test]
debug = 0
""",
            encoding="utf-8",
        )
        with (root / "lib.rs").open("w", encoding="utf-8") as lib:
            for name in ("layout", "input", "session", "acceptance"):
                path = desktop / "src" / "ui" / (name + ".rs")
                if name == "acceptance":
                    lib.write("#[cfg(test)]\n")
                lib.write(f'#[path = {json.dumps(str(path), ensure_ascii=False)}] pub mod {name};\n')

        env = os.environ.copy()
        env.setdefault("CARGO_HOME", str(Path.home() / ".cargo"))
        env.setdefault("RUSTUP_HOME", str(Path.home() / ".rustup"))
        env.update(
            HOME=str(home),
            TMPDIR=tmp,
            XDG_CONFIG_HOME=str(home / "config"),
            XDG_CACHE_HOME=str(home / "cache"),
            XDG_DATA_HOME=str(home / "data"),
            CARGO_TARGET_DIR=str(root / "target"),
            CARGO_NET_OFFLINE="true",
            CARGO_BUILD_JOBS="1",
        )
        for name in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(name, None)

        def cargo(*args):
            subprocess.run(["cargo", *args], cwd=root, env=env, check=True)

        cargo("test", "--offline", "-j1", "--lib", "--", "--test-threads=1")
        cargo("clippy", "--locked", "--offline", "-j1", "--lib", "--tests",
              "--profile", "test", "--", "-D", "warnings")


if __name__ == "__main__":
    main()
