#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a GTK-free policy CLI, then test only fresh profiles. No plugins or Wine."""
import fcntl
import hashlib
import os
from pathlib import Path
import resource
import shlex
import signal
import stat
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def build(folder, env):
    flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "glib-2.0"],
                                    env=env, text=True).split()
    binary = folder / "test_plugin_policy"
    args = shlex.split(os.environ.get("CXX", "c++"))
    args += ["-std=c++17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-UNDEBUG", "-Ilibs/ardour"]
    # Exercise inclusion after Xlib without making X11 a build dependency.
    example = """#define Status int
#include "lab_plugin_policy.h"
using Result = DAWLab::PluginPolicy::Result;
Status code = static_cast<int>(Result::Ok);
"""
    subprocess.run(args + ["-fsyntax-only", "-x", "c++", "-"],
                   input=example, text=True, cwd=ROOT, env=env, check=True)
    args += ["-DDAWLAB_POLICY_TEST", "libs/ardour/lab_plugin_policy.cc", "tools/lab/test_plugin_policy.cc"]
    subprocess.run(args + flags + ["-o", binary], cwd=ROOT, env=env, check=True)
    return binary


def verify(tmp):
    env = {"HOME": str(tmp / "home"), "XDG_CONFIG_HOME": str(tmp / "config"),
           "TMPDIR": str(tmp), "LC_ALL": "C", "PATH": os.environ["PATH"]}
    binary = build(tmp, env)
    subprocess.run([binary, "--test-api"], env=dict(env, XDG_CONFIG_HOME=str(tmp / "api")), check=True)
    print("PASS  C++ API, missing file, two loaded snapshots, ABA, size and count limits")

    def cli(*args, expected="Ok", environ=env, **kwargs):
        p = subprocess.run([binary, *args], env=environ, capture_output=True, timeout=5, **kwargs)
        assert not p.stderr and p.returncode == int(expected != "Ok"), (args, p)
        data = dict(line.split("=", 1) for line in p.stdout.decode().splitlines())
        assert data["status"] == expected, (args, data, expected)
        if expected.endswith("Unavailable"):
            assert data["allowed"] == "false" and data["target"] == "Bridge"
        return data

    profile = tmp / "config/dawlab9"
    ini = profile / "plugin-hosts.ini"
    first = cli("defaults")
    assert first == dict(status="Ok", revision="missing", host="Auto", wine="", prefix="",
                         dxvk="false", vkd3d="false", overrides="0")
    native = ("LV2", "urn:тест/Плагин = [голос] #🎙")
    windows = ("Windows_VST", native[1])
    ready = ("bridge", "wine", "prefix")
    assert cli("decide", *native)["target"] == "InProcess"
    for fmt in ("Windows_VST", "Windows_VST3", "VST3"):
        flags = ("windows",) if fmt == "VST3" else ()
        cli("decide", fmt, "p", *flags, expected="BridgeUnavailable")
        cli("decide", fmt, "p", *flags, "bridge", expected="WineUnavailable")
        cli("decide", fmt, "p", *flags, "bridge", "wine", expected="PrefixUnavailable")
        ok = cli("decide", fmt, "p", *flags, *ready)
        assert ok["allowed"] == "true" and ok["target"] == "Bridge" and ok["windows"] == "true"
    assert not profile.exists(), "Reading defaults must not create a profile"

    wine = "/тест/Путь с пробелами/工具/wine64"
    prefix = "/выделенный/дубль=2;#[]/a\\b"
    rev = cli("--expect", "missing", "defaults", "host=Bridge", "dxvk=true", "vkd3d=true",
              "wine=" + wine, "prefix=" + prefix)["revision"]
    assert stat.S_IMODE(ini.stat().st_mode) == 0o600
    assert hashlib.sha256(ini.read_bytes()).hexdigest() == rev
    cli("decide", *native, expected="BridgeUnavailable")
    assert cli("decide", *native, "bridge")["target"] == "Bridge"
    cli("set", *native, "host=Auto", "wine=", "dxvk=false")
    override = cli("get", *native)
    assert override["fields"].split() == ["host", "wine", "dxvk"]
    assert override["host"] == "Auto" and override["wine"] == "" and override["prefix"] == prefix
    assert override["dxvk"] == "false" and override["vkd3d"] == "true"
    assert cli("decide", *native)["target"] == "InProcess"
    other = cli("get", *windows)
    assert other["override"] == "false" and other["wine"] == wine and other["dxvk"] == "true"
    cli("set", *windows, "host=InProcess", "prefix=", "vkd3d=false")
    cli("decide", *windows, expected="BridgeUnavailable")
    forced = cli("decide", *windows, *ready)
    assert forced["host"] == "InProcess" and forced["target"] == "Bridge"
    assert forced["prefix"] == "" and forced["vkd3d"] == "false"
    cli("set", *native, "dxvk=inherit")
    assert cli("get", *native)["dxvk"] == "true"
    cli("reset", "defaults")
    assert cli("defaults")["overrides"] == "2"
    assert cli("get", *native)["prefix"] == ""
    cli("reset", *native)
    assert cli("defaults")["overrides"] == "1"
    cli("set", *windows, "host=inherit", "prefix=inherit", "vkd3d=inherit")
    assert cli("defaults")["overrides"] == "0"
    cli("set", *native, "host=Bridge")
    cli("decide", *native, expected="BridgeUnavailable")
    cli("reset", "all")
    assert cli("defaults")["overrides"] == "0"
    print("PASS  Unicode, format+ID, field inheritance, explicit empty/false, resets, isolation")

    original = ini.read_bytes()
    for fmt, uid in (("bad", "x"), ("LV2", ""), ("LV2", "  "), ("LV2", "x\ny"),
                     ("LV2", "\x1b"), ("LV2", "x" * 1025), ("VST3", b"\xff")):
        cli("set", fmt, uid, "host=Bridge", expected="InvalidKey")
    for value in ("wine", "~/wine", "/../file", "/a/./wine", "/a//b", "/", "/x/",
                  "/a/new\nline", "/a/\x7f", "/" + "x" * 256, "/x" * 2049):
        cli("defaults", "wine=" + value, expected="InvalidWine")
        cli("set", *native, "prefix=" + value, expected="InvalidPrefix")
    cli("defaults", "host=remote", expected="InvalidHost")
    cli("--expect", rev, "defaults", "host=Bridge", expected="Conflict")
    assert ini.read_bytes() == original
    for bad, status in (
        (b"", "InvalidFile"), (b"\xff", "InvalidFile"), (original + b"\0", "InvalidFile"),
        (original.replace(b"version=1", b"version=2"), "UnsupportedVersion"),
        (original.replace(b"Auto", b"Unknown"), "InvalidHost"),
        (original.replace(b"wine=", b"wine=relative"), "InvalidWine"),
        (original.replace(b"wine=", b"wine=/bad\\q"), "InvalidFile"),
        (original.replace(b"vkd3d=false", b"vkd3d=maybe"), "InvalidFile"),
        (original.replace(b"dxvk=false", b"extra=false"), "InvalidFile"),
        (original + b"wine=/other\n", "InvalidFile"),
        (original + b"[Defaults]\n", "InvalidFile"),
        (original + b"[Plugin LV2 YQ==!]\nhost=Bridge\n", "InvalidKey"),
        (b"#" * (1024 * 1024 + 1), "LimitExceeded"),
    ):
        ini.write_bytes(bad)
        cli("reset", "all", expected=status)
        assert ini.read_bytes() == bad
    ini.write_bytes(original)
    print("PASS  invalid paths, IDs, broken and future INI rejected without overwrite")

    lock = os.open(profile, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        cli("defaults", "dxvk=true", expected="Busy")
    finally:
        os.close(lock)

    def short_write():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (32, 32))

    cli("defaults", "dxvk=true", expected="IoError", preexec_fn=short_write)
    assert ini.read_bytes() == original and list(profile.iterdir()) == [ini]
    token = cli("defaults")["revision"]
    writers = [subprocess.Popen([binary, "--expect", token, "set", "LV2", f"p{i}", "host=Bridge"],
                                env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE) for i in range(4)]
    results = []
    for writer in writers:
        stdout, stderr = writer.communicate(timeout=5)
        assert not stderr and writer.returncode in (0, 1)
        results.append(stdout.splitlines()[0])
    assert results.count(b"status=Ok") == 1 and set(results) <= {b"status=Ok", b"status=Busy", b"status=Conflict"}
    assert cli("defaults")["overrides"] == "1" and list(profile.iterdir()) == [ini]
    print("PASS  directory lock, failed short write cleanup, one of four concurrent writers")

    sentinel = tmp / "sentinel"
    sentinel.write_bytes(original)
    ini.unlink()
    ini.symlink_to(sentinel)
    cli("reset", "all", expected="InvalidFile")
    assert ini.is_symlink() and sentinel.read_bytes() == original
    ini.unlink()
    os.link(sentinel, ini)
    cli("defaults", expected="InvalidFile")
    ini.unlink()
    os.mkfifo(ini)
    cli("defaults", expected="InvalidFile")
    ini.unlink()
    profile.rmdir()
    profile.symlink_to(tmp)
    cli("reset", "all", expected="InvalidProfile")
    assert not (tmp / "plugin-hosts.ini").exists()
    cli("defaults", environ=dict(env, XDG_CONFIG_HOME="relative"), expected="InvalidProfile")
    home_env = {k: v for k, v in env.items() if k != "XDG_CONFIG_HOME"}
    home_env["HOME"] += "/"
    cli("defaults", "host=Auto", environ=home_env)
    assert (tmp / "home/.config/dawlab9/plugin-hosts.ini").is_file()
    assert not (tmp / "home/.config/ardour9").exists()
    assert cli("defaults", environ=home_env)["revision"] != "missing"
    cli("defaults", environ={"PATH": env["PATH"]}, expected="InvalidProfile")
    print("PASS  unsafe targets rejected, XDG and HOME isolated from Ardour")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O")
    with tempfile.TemporaryDirectory(prefix="lab-policy-") as directory:
        verify(Path(directory))
