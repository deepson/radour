#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build synthetic twins and exercise Studio 53's native scanner and Dummy engine."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
PINS = {
    "bin/ardour9-lua": "da03b26399e1c71d93f87a3e5a6c4c71ca3ceade06ce98b51852f7028bd7e005",
    "lib/ardour9/libardour.so.3.0.0": "e8d0b95cdfb52ce04f11c7883fc00ced04e80542230786a65f268ddf74b6e258",
    "lib/ardour9/ardour-vst-scanner": "b99dfebf4a4ac4a5d0a3d7e531510c3b39abf349489db1981583d5a6838fd310",
    "lib/ardour9/luasession": "f36c79500dcdc72f18275ab14d33a5f69d2f6cfea4f1cb775f125ef4c301c953",
    "lib/ardour9/dawlab-pair-windows": "c2a6e989a8d598ee769daa6a9b5f4729a4afde2b86e0ccd8619e42a4b82a212a",
    "lib/ardour9/backends/libdummy_audiobackend.so": "4b0784a8582dffee026275b83c06d97eac945c28c7a0e0911a1abb6179856b8d",
}


def pinned(path, sha):
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != sha:
        raise ValueError(f"Unexpected build: {path.name}")
    return raw


def fixtures(source, temp, env):
    gain = pinned(source / "tools/lab/wine_probe/gain.c",
                  "c27e24ec19e703ae9625deda48702e0617b576ee36dd8522c51660a59feb9512")
    header = pinned(source / "libs/ardour/ardour/vestige/vestige.h",
                    "67c81979354b9d6bae5ff19beb288654faa3577b8586df9d669129b8c727d26c")
    include = temp / "ardour/vestige"
    include.mkdir(parents=True)
    (include / "vestige.h").write_bytes(header)
    # Same display name in both binaries. Only the VST2 ID differs.
    for stem, code in (("A", gain), ("B", gain.replace(b"'p', '1'", b"'p', '2'"))):
        (temp / "gain.c").write_bytes(code)
        common = ["-std=c11", "-O2", "-fno-fast-math", "-Wall", "-Wextra", "-Werror",
                  "-I.", "-shared", "gain.c"]
        for compiler, opts, ext in (
            ("gcc", ["-fPIC", "-fvisibility=hidden"], ".so"),
            ("x86_64-w64-mingw32-gcc", ["-ffreestanding", "-nostdlib",
                                       "-Wl,--entry,0,--no-insert-timestamp"], ".dll")
        ):
            subprocess.run(["/usr/bin/" + compiler, *common, *opts, "-o", stem + ext],
                           cwd=temp, env=env, check=True, timeout=30)
        (temp / (stem + ".dll")).chmod(0o600)


def bridge_paths(temp, env):
    """Reuse the non-Wine receivers with both new PE files and their actual basenames."""
    paths = runpy.run_path(str(HERE / "test_paths.py"))
    subprocess.run(["/usr/bin/g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-rdynamic",
                    HERE / "probe.cc", "-pthread", "-ldl", "-o", "host"], check=True, cwd=temp, env=env, timeout=30)
    for name in ("Keys", "Renamed"):
        root = temp / name
        (root / "home").mkdir(parents=True)
        (root / "bin").mkdir()
        for file in ("mock-wine", "probe"):
            os.link(temp / "host", root / "bin" / file)
        bridge = root / "data/yabridge"
        bridge.mkdir(parents=True)
        (bridge / "yabridge-host.exe").touch(mode=0o700)
        (bridge / "libyabridge-vst2.so").write_bytes(paths["library"]("vst2"))
        (root / "wrappers").mkdir()
        expected = {}
        for letter, filename in (("A", "Keys"), ("B", name)):
            prefix = Path("pfx-" + letter)
            (root / prefix / "dosdevices").mkdir(parents=True)
            dll = prefix / "drive_c/Program Files/VstPlugins" / (filename + ".dll")
            (root / dll).parent.mkdir(parents=True)
            os.link(temp / (letter + ".dll"), root / dll)
            # probe.cc has fixed, distinct wrapper aliases. Both DLL targets
            # have the same basename during the first pass.
            wrapper = root / "wrappers" / ("Gain" + letter + ".so")
            wrapper.write_bytes(paths["library"]("chainloader-vst2"))
            wrapper.with_suffix(".dll").symlink_to(Path("/lab") / dll)
            expected[str(Path("/lab") / dll)] = "/lab/" + str(prefix)
        result = subprocess.run(paths["sandbox"](root, "absolute") + ["vst2"], cwd=temp, env=env,
                                check=True, capture_output=True, timeout=10, text=True)
        lines = [line.split("\t") for line in result.stdout.splitlines()]
        if len(lines) != 4 or lines[0] != lines[-1] or lines[0][::2] != ["parent", "<unset>"] or len(lines[0]) != 3:
            raise ValueError("Unexpected bridge parent")
        actual, children, sockets = {}, set(), set()
        for role, child, ppid, host, fmt, plugin, sock, owner, loader, server, prefix in lines[1:3]:
            if (role, ppid, fmt, owner, loader, server) != (
                    "child", lines[0][1], "VST2", lines[0][1], paths["LOADER"], paths["SERVER"]):
                raise ValueError("Unexpected bridge receiver")
            if host != "/lab/data/yabridge/yabridge-host.exe":
                raise ValueError("Unexpected bridge host")
            actual[plugin] = prefix
            sockets.add(sock)
            children.add(child)
        if expected != actual or len(children) != 2 or len(sockets) != 2:
            raise ValueError("Wrong prefix for DLL")
        print("PASS yabridge mock", sorted(actual.items()))


def run(studio, source):
    studio = studio.resolve(strict=True)
    for path, digest in PINS.items():
        pinned(studio / path, digest)
    with tempfile.TemporaryDirectory() as td:
        temp = Path(td)
        env = dict(PATH="/usr/bin:/bin", HOME=td, TMPDIR=td, LC_ALL="C")
        fixtures(source, temp, env)
        bridge_paths(temp, env)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        args = ["/usr/bin/bwrap", "--unshare-all", "--die-with-parent", "--new-session",
                "--cap-drop", "ALL", "--clearenv", "--proc", "/proc", "--dev", "/dev",
                "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/profile",
                "--dir", "/empty", "--perms", "0700", "--dir", "/profile/run"]
        for path in ("/usr/lib", "/usr/share/locale", "/usr/bin/bash", "/usr/bin/readlink",
                     "/usr/bin/python3", "/etc/ld.so.cache", "/etc/localtime"):
            args += ["--ro-bind", path, path]
        args += ["--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib",
                 "--symlink", "usr/lib", "/lib64", "--tmpfs", "/usr/lib/wine"]
        for name in ("passwd", "group"):
            args += ["--ro-bind", temp / name, "/etc/" + name]
        for sub in ("etc", "lib", "share", "bin"):
            args += ["--ro-bind", studio / sub, "/studio/" + sub]
        backend = "lib/ardour9/backends"
        args += ["--tmpfs", "/studio/" + backend, "--ro-bind", studio / backend / "libdummy_audiobackend.so",
                 "/studio/" + backend + "/libdummy_audiobackend.so"]
        for name in ("identity.py", "native.lua", "native_driver.py"):
            args += ["--ro-bind", HERE / name, "/probe/" + name]
        for name in ("A.so", "B.so", "A.dll", "B.dll"):
            args += ["--ro-bind", temp / name, "/probe/" + name]
        settings = dict(PATH="/usr/bin:/bin", LC_ALL="C.UTF-8", HOME="/profile", XDG_DATA_HOME="/profile/share",
                        XDG_CACHE_HOME="/profile/cache", XDG_CONFIG_HOME="/profile/config",
                        XDG_RUNTIME_DIR="/profile/run", LAB_IDENTITY="sandbox")
        for family in ("lv2", "ladspa", "vst", "vst3", "lxvst", "clap"):
            for lib in ("/usr/lib", "/usr/local/lib", "/usr/lib/x86_64-linux-gnu"):
                folder = Path(lib) / family
                if folder.is_dir():
                    args += ["--tmpfs", folder]
            settings[family.upper() + "_PATH"] = "/empty"
        for key, value in settings.items():
            args += ["--setenv", key, value]
        args += ["--chdir", "/probe", "--", "/usr/bin/python3", "-IB", "/probe/native_driver.py"]
        result = subprocess.run(args, cwd=temp, env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=60, text=True)
        if result.returncode or result.stdout.splitlines().count("PASS native paired VST2 identity, Dummy 48 kHz") != 1:
            raise SystemExit(result.stdout + result.stderr[-4000:])
        print(result.stdout, end="")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--studio", type=Path, required=True)
    cli.add_argument("--source", type=Path, required=True)
    run(**vars(cli.parse_args()))
