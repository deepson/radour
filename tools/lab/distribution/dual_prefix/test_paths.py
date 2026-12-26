# SPDX-License-Identifier: GPL-3.0-or-later
"""One native host, two real yabridge wrappers and two native mock receivers."""
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
LAB = Path("/lab")
LOADER = "/lab/bin/mock-wine"
SERVER = "/lab/bin/mock-server"
UNSET = "<unset>"
# Arch yabridge 5.1.1-10, Linux x86_64. Do not follow a user's plugin paths.
DIGEST = {
    "chainloader-vst2": "b9aa776000c716eb782b2e9c27ed1a31f6a8540b18126513373dc932e025b48d",
    "vst2": "59bdb96357be29a6793e89216b7a7158ab7d8e93ffe102b7af5537c094a6300d",
    "chainloader-vst3": "90935fc600cbcd4a1fc01b80598a5ba9c3f9a37175b1a91e35bb59e0793fc0f1",
    "vst3": "e57baf44a5245c19e3acae8dcd8741894b95af212b3441f61c07ad25e1fb6604",
}


def library(name):
    data = Path(f"/usr/lib/libyabridge-{name}.so").read_bytes()
    if hashlib.sha256(data).hexdigest() != DIGEST[name]:
        raise ValueError(f"unverified yabridge build: {name}")
    return data


def fixture(root, kind, scenario):
    bridge = root / "data/yabridge"
    bridge.mkdir(parents=True)
    (bridge / "yabridge-host.exe").touch(mode=0o700)  # discovery only, zero bytes
    (bridge / f"libyabridge-{kind}.so").write_bytes(library(kind))
    chainloader = library("chainloader-" + kind)
    expected = {}
    for letter in ("A", "B"):
        name = "Gain" + letter
        prefix = Path(letter)
        if letter == "A" or scenario != "missing":
            (root / prefix / "dosdevices").mkdir(parents=True)
        suffix = ".dll" if kind == "vst2" else ".vst3"
        target = prefix / "drive_c/Program Files" / (name + suffix)
        selected = str(LAB / prefix)
        if letter == "B" and scenario == "missing":
            selected = UNSET
        if letter == "B" and scenario == "outside":
            target = Path("external") / target.name
            selected = UNSET
        if letter == "B" and scenario == "nested":
            (root / target.parent / "dosdevices").mkdir(parents=True)
            selected = str(LAB / target.parent)
        if letter == "B" and scenario == "alias":
            (root / target.parent).mkdir(parents=True)
            (root / target.parent / "dosdevices").symlink_to("/lab/A/dosdevices")
            selected = str(LAB / target.parent)
        if scenario == "override":
            selected = "/lab/A"
        (root / target.parent).mkdir(parents=True, exist_ok=True)
        # Just enough PE metadata to identify AMD64. No sections, no code.
        (root / target).write_bytes(b"MZ" + bytes(58) + struct.pack("<I", 64) +
                                    b"PE\0\0\x64\x86" + bytes(16) + b"\x00\x20\x0b\x02")
        base = Path("wrappers")
        if kind == "vst3":
            base /= f"{name}.vst3/Contents"
            wrapper = base / "x86_64-linux" / (name + ".so")
            link = base / "x86_64-win" / target.name
        else:
            wrapper = base / (name + ".so")
            link = base / target.name
        (root / wrapper.parent).mkdir(parents=True, exist_ok=True)
        (root / link.parent).mkdir(parents=True, exist_ok=True)
        (root / wrapper).write_bytes(chainloader)
        if scenario in ("chain", "outside"):
            # A convincing intermediate prefix must not decide the result.
            alias = Path("A/drive_c/alias") / target.name
            (root / alias.parent).mkdir(parents=True, exist_ok=True)
            (root / alias).symlink_to(os.path.relpath(target, alias.parent))
            (root / link).symlink_to(os.path.relpath(alias, link.parent))
        else:
            (root / link).symlink_to(LAB / target)
        expected[str(LAB / target)] = selected
    return expected


def sandbox(root, scenario):
    args = ["/usr/bin/bwrap", "--unshare-all", "--die-with-parent", "--new-session",
            "--cap-drop", "ALL", "--clearenv", "--tmpfs", "/tmp", "--proc", "/proc",
            "--ro-bind", str(root), "/lab", "--symlink", "lib", "/lib64", "--chdir", "/lab"]
    for lib in ("ld-linux-x86-64.so.2", "libc.so.6", "libgcc_s.so.1", "libstdc++.so.6", "libm.so.6"):
        args += ["--ro-bind", "/usr/lib/" + lib, "/lib/" + lib]
    env = dict(LD_LIBRARY_PATH="/lib", PATH="/lab/bin:/lab/data/yabridge", WINELOADER=LOADER,
               WINESERVER=SERVER, HOME="/lab/home", XDG_DATA_HOME="/lab/data",
               XDG_RUNTIME_DIR="/tmp", TMPDIR="/tmp")
    if scenario == "override":
        env["WINEPREFIX"] = "/lab/A"
    for key, value in env.items():
        args += ["--setenv", key, value]
    return args + ["--", "/lab/bin/probe"]


class DualPrefix(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.work = Path(temp.name)
        cls.env = dict(PATH="/usr/bin", HOME=temp.name, TMPDIR=temp.name, LC_ALL="C")
        subprocess.run(["/usr/bin/g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-rdynamic",
                        str(HERE / "probe.cc"), "-pthread", "-ldl", "-o", "probe"],
                       check=True, cwd=cls.work, env=cls.env, timeout=30)

    def test_routing(self):
        for kind in ("vst2", "vst3"):
            for scenario in ("absolute", "chain", "outside", "missing", "nested", "alias", "override"):
                with self.subTest(kind=kind, scenario=scenario):
                    self.check_pair(kind, scenario)

    def check_pair(self, kind, scenario):
        root = self.work / kind / scenario
        (root / "bin").mkdir(parents=True)
        (root / "home").mkdir()
        for filename in ("probe", "mock-wine"):
            os.link(self.work / "probe", root / "bin" / filename)
        expected = fixture(root, kind, scenario)
        result = subprocess.run(sandbox(root, scenario) + [kind], cwd=root, env=self.env,
                                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=8)
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        lines = result.stdout.splitlines()
        self.assertEqual(len(lines), 4)
        self.assertEqual(lines[0], lines[-1])
        parent, pid, override = lines[0].split("\t")
        self.assertEqual(parent, "parent")
        self.assertEqual(override, "/lab/A" if scenario == "override" else UNSET)
        children, sockets, observed = set(), set(), {}
        for line in lines[1:3]:
            role, child, ppid, host, fmt, plugin, sock, owner, loader, server, prefix = line.split("\t")
            self.assertEqual((role, ppid, owner, fmt), ("child", pid, pid, kind.upper()))
            self.assertEqual(host, "/lab/data/yabridge/yabridge-host.exe")
            self.assertEqual((loader, server), (LOADER, SERVER))
            children.add(child)
            sockets.add(sock)
            observed[plugin] = prefix
        self.assertEqual((len(children), len(sockets)), (2, 2))
        print(kind, scenario, dict(sorted(observed.items())), flush=True)
        self.assertEqual(observed, expected)


if __name__ == "__main__":
    unittest.main()
