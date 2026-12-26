# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic dry runs. With --work also test both pinned Linux bridges in private roots."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("runtime_plan", HERE / "runtime_plan.py")
api = importlib.util.module_from_spec(spec)
spec.loader.exec_module(api)
WORK = None

# SHA-256 of Linux library, chainloader, and selected source files.
RELEASE = ("59bdb96357be29a6793e89216b7a7158ab7d8e93ffe102b7af5537c094a6300d",
           "b9aa776000c716eb782b2e9c27ed1a31f6a8540b18126513373dc932e025b48d")
DEVELOPMENT = ("b4412de09e5c5838ac6172efeb1259cb0824d21a459e9017ea35568ba67d4bde",
               "b4533abe7eb6a1699fec7d3bb8343c8a7c72f6da23f6305b03fde33dbe7e41bf")
HOST = "c5a217656e2b1f7410135e3578a5b4c1992ed7f0adea9210cedef359f4fd1c26"
ARCHIVE = "f293ee18dea102d1ee392b06763241f7cd8f70560c4ae239eb6d4ce55148eee0"


def report(slot, runtime):
    prefix = "/lab/pfx " + slot
    wine = "/lab/runtime " + runtime + "/bin/wine"
    folder = "/lab/" + ("left" if slot == "A" else "right")
    env = dict(WINEPREFIX=prefix, WINELOADER=wine, WINESERVER=wine + "server", WINEDEBUG="-all",
               DAWLAB_WINDOWS_VST2=folder, DAWLAB_YABRIDGE_LIBDIR="/lab/runtime/yabridge")
    if runtime == "B":
        env["WINEDLLOVERRIDES"] = "dxgi=n"
    return dict(schema=1, ok=True, dry_run=True, root="/lab", prefix=prefix, scan=dict(vst2=folder),
                plugins=1, sha256=slot.lower() * 64, wine=wine, environment=env)


class Plan(unittest.TestCase):
    def setUp(self):
        self.pair = [report("A", "A"), report("B", "B")]
        self.files = {name: "1" * 64 for r in self.pair for name in
                      (r["wine"], r["wine"] + "server", r["prefix"] + "/drive_c/Keys.dll")}
        self.pin = api.bind(self.pair, self.files)

    def test_native_pair_limit(self):
        self.assertFalse(api.plan(*self.pair)["compatible"])
        self.assertTrue(api.plan(self.pair[0], report("B", "A"))["compatible"])
        other = report("B", "A")
        other["environment"]["WINEDLLOVERRIDES"] = "dxgi=n"
        self.assertFalse(api.plan(self.pair[0], other)["compatible"])

    def test_discovery_and_host(self):
        for row in self.pair:
            prefix = row["prefix"]
            version = api.child_environment(self.pair, self.files, self.pin, prefix)
            host = api.child_environment(self.pair, self.files, self.pin, prefix, dll=prefix + "/drive_c/Keys.dll")
            self.assertEqual(host, version)
            self.assertEqual(host["WINELOADER"], row["wine"])
            self.assertEqual(host["WINESERVER"], row["wine"] + "server")
            self.assertNotIn("DAWLAB_WINDOWS_VST2", host)

    def test_fail_closed(self):
        for prefix, target in ((None, None), ("/lab/pfx X", None), ("/lab/pfx A", "/lab/pfx A/drive_c/Other.dll"), ("/lab/pfx A", "/lab/pfx B/drive_c/Keys.dll"),
                               ("/lab/pfx A", "/lab/pfx A/drive_c/../x.dll"), ("/lab/pfx A", "/tmp/tool.exe")):
            with self.subTest(prefix=prefix, target=target), self.assertRaises(ValueError):
                api.child_environment(self.pair, self.files, self.pin, prefix, dll=target)
        self.pair[1]["sha256"] = "c" * 64
        with self.assertRaisesRegex(ValueError, "Изменился план"):
            api.child_environment(self.pair, self.files, self.pin, "/lab/pfx A")

    def test_changed_files(self):
        for name in self.files:
            changed = dict(self.files)
            changed[name] = "2" * 64
            with self.subTest(path=name), self.assertRaisesRegex(ValueError, "Изменился план"):
                api.child_environment(self.pair, changed, self.pin, "/lab/pfx A")
            del changed[name]
            with self.assertRaises(ValueError):
                api.bind(self.pair, changed)

    def test_mixed_server_and_extra_plugins(self):
        second = report("B", "A")
        second["wine"] += "64"
        second["environment"]["WINELOADER"] = second["wine"]
        with self.assertRaisesRegex(ValueError, "Неоднозначная пара"):
            api.bind([self.pair[0], second], self.files)
        self.pair[1]["plugins"] = 2
        with self.assertRaisesRegex(ValueError, "одну DLL"):
            api.bind(self.pair, self.files)

    def test_invalid_loader_pair(self):
        for change in (dict(WINESERVER="/foreign/wineserver"), dict(WINELOADER="/lab/proton"),
                       dict(WINEDLLPATH="/old"), dict(WINEPREFIX="/lab/pfx A"), dict(WINEDEBUG="+all"),
                       dict(WINEDLLOVERRIDES="unknown=n"), dict(WINELOADER="wine")):
            other = report("B", "B")
            other["environment"].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                api.plan(self.pair[0], other)

    def test_unsupported(self):
        for change in (dict(ok=False), dict(wine="/steam/proton"), dict(plugins=True),
                       dict(scan={"vst3": "/lab/right"}), dict(sha256="wrong"), dict(dry_run=False)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                api.plan(self.pair[0], dict(self.pair[1], **change))
        with self.assertRaises(ValueError):
            api.plan(self.pair[0], self.pair[0])

    def test_cli(self):
        with tempfile.TemporaryDirectory() as td:
            a, b = Path(td) / "a", Path(td) / "b"
            a.write_text(json.dumps(self.pair[0]))
            for expected, data in ((0, json.dumps(report("B", "A"))), (1, json.dumps(self.pair[1])),
                                   (2, '{"schema":1,"schema":1}')):
                b.write_text(data)
                result = subprocess.run([sys.executable, "-IB", HERE / "runtime_plan.py", a, b],
                                        cwd=td, capture_output=True, timeout=5)
                self.assertEqual(result.returncode, expected, result.stderr)
                self.assertEqual(json.loads(result.stdout)["compatible"], expected == 0)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def pinned(path, digest):
    data = path.read_bytes()
    if sha(data) != digest:
        raise ValueError(f"Unexpected file: {path.name}")
    return data


def sandbox(root, settings):
    args = ["/usr/bin/bwrap", "--unshare-all", "--die-with-parent", "--new-session",
            "--cap-drop", "ALL", "--clearenv", "--tmpfs", "/tmp", "--proc", "/proc",
            "--dev", "/dev", "--ro-bind", "/usr/bin/bash", "/bin/sh", "--ro-bind", root, "/lab",
            "--ro-bind", "/usr/lib", "/usr/lib",
            "--tmpfs", "/usr/lib/wine", "--symlink", "usr/lib", "/lib64", "--symlink", "usr/lib", "/lib",
            "--ro-bind", "/usr/bin/python3", "/usr/bin/python3", "--chdir", "/lab"]
    for k, v in settings.items():
        args += ["--setenv", k, v]
    return args + ["--", "/lab/probe"]


class Bridge(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if WORK is None:
            raise unittest.SkipTest("use --work to run pinned yabridge binaries")
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.root = root = Path(temp.name)
        cls.env = dict(PATH="/usr/bin", HOME=temp.name, TMPDIR=temp.name, LC_ALL="C")
        cls.settings = dict(PATH="/lab/router", HOME="/lab/home", TMPDIR="/tmp", XDG_RUNTIME_DIR="/tmp",
                            XDG_DATA_HOME="/lab/data", LAB_MOCK="1")
        for folder in ("home", "router", "data/yabridge"):
            (root / folder).mkdir(parents=True)
        (root / "data/yabridge/yabridge-host.exe").touch(mode=0o700)  # zero bytes, never executed
        # Synthetic equivalent of the absolute-path branch of winegcc's
        # launcher. Exercise dirname and PATH without running any .exe file.
        host = root / "data/yabridge/mock-host"
        host.write_text("""#!/bin/sh
set -e
test -z "${WINELOADER+x}" && test -z "${WINESERVER+x}" || exit 127
dir=$(dirname "$0")
export WINEDLLPATH="$dir:$WINEDLLPATH"
exec wine "$dir/yabridge-host.exe.so" "$@"
""")
        host.chmod(0o700)
        dirname = root / "router/dirname"
        dirname.write_bytes(Path("/usr/bin/dirname").read_bytes())
        dirname.chmod(0o700)
        (root / "runtime_plan.py").write_bytes((HERE / "runtime_plan.py").read_bytes())
        router = root / "router/wine"
        router.write_bytes((HERE / "mock_router.py").read_bytes())
        router.chmod(0o700)
        subprocess.run(["/usr/bin/g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-rdynamic",
                        HERE / "bridge.cc", "-o", "probe", "-pthread", "-ldl"],
                       env=cls.env, cwd=root, check=True, timeout=30)
        for label, folder in (("A", "left"), ("B", "right")):
            binary = root / ("runtime " + label) / "bin/wine"
            binary.parent.mkdir(parents=True)
            subprocess.run(["/usr/bin/gcc", "-Wall", "-Wextra", "-Werror", '-DLABEL="mock-' + label + '"',
                            HERE / "receiver.c", "-o", binary], env=cls.env, cwd=root, check=True, timeout=20)
            binary.with_name("wineserver").write_bytes(("server mock " + label).encode())
            prefix = root / ("pfx " + label)
            (prefix / "dosdevices").mkdir(parents=True)
            dll = prefix / "drive_c/Program Files/Keys.dll"
            dll.parent.mkdir(parents=True)
            dll.write_bytes(b"MZ" + bytes(58) + struct.pack("<I", 64) +
                            b"PE\0\0\x64\x86" + bytes(16) + b"\x00\x20\x0b\x02" + label.encode())
            (root / folder).mkdir()
            (root / folder / "Keys.dll").symlink_to(Path("/lab") / dll.relative_to(root))

    def test_sources(self):
        base = WORK / "bridge-rt/yabridge-5.1.1/src"
        for name, digest in (
            ("plugin/utils.cpp", "e3942d0d268f2ad8754e3e998fd06d155b4ffefcb9e46ad964be869149201c55"),
            ("plugin/host-process.cpp", "51b8fcd10e6cad19d92b164de77c9a7804f87f16bcc682f91d1c91876fa66767"),
            ("common/process.cpp", "364150ae6112b8f5a57f8966dda5413019cfc7b8e14ae428281d770ab50587f5"),
        ):
            pinned(base / name, digest)
        archive = WORK / "bridge-upgrade/yabridge-7529c2d6-source.tar.gz"
        pinned(archive, ARCHIVE)
        with tarfile.open(archive, "r:gz") as src:
            def read(name):
                return src.extractfile("yabridge-7529c2d67330f7507649e903ce90782b58153a95/src/" + name).read()
            utils = read("plugin/utils.cpp")
            self.assertIn(b'process.arg("--version")', utils)
            self.assertIn(b'process.environment(create_host_env())', utils)
            self.assertIn(b'child.environment(plugin_info.create_host_env())', read("plugin/host-process.cpp"))
            self.assertIn(b'info_.wine_version()', read("plugin/bridges/common.h"))

    def test_stock_pair(self):
        # Reuse the read-only select() from the pinned candidate. The dummy
        # profile preparation and IDs do not invoke any installed helper.
        source = WORK / "box/candidate-60/lib/ardour9/dawlab-pair-windows"
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            module = base / "pair.py"
            module.write_bytes(pinned(source, "c2a6e989a8d598ee769daa6a9b5f4729a4afde2b86e0ccd8619e42a4b82a212a"))
            spec = importlib.util.spec_from_file_location("stock_pair", module)
            pair = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(pair)
            prefixes = [base / "A", base / "B"]
            for prefix in prefixes:
                (prefix / "dosdevices").mkdir(parents=True)
                (prefix / "drive_c").mkdir()
                dll = prefix / "drive_c/Keys.dll"
                dll.touch()
                folder = base / ("scan" + prefix.name)
                folder.mkdir()
                (folder / "Keys.so").touch()
                (folder / "Keys.dll").symlink_to(dll)

            pair.known_ids = lambda cache, wrapper, target: [ord(target.parents[1].name)]
            args = SimpleNamespace(wine=None, prefix=prefixes)
            parent = {"XDG_CACHE_HOME": td}
            for second in ("A", "B"):
                rows = [report("A", "A"), report("B", second)]
                # Keep override settings identical to isolate binary selection.
                rows[1]["environment"].pop("WINEDLLOVERRIDES", None)

                def prepare(query, *unused):
                    row = rows[prefixes.index(query.prefix)]
                    folder = base / ("scan" + query.prefix.name)
                    env = dict(row["environment"], WINEPREFIX=str(query.prefix), DAWLAB_WINDOWS_VST2=str(folder))
                    return env, dict(row, scan={"vst2": str(folder)})

                stub = SimpleNamespace(executable=Path, absolute=Path, plain=Path, prepare=prepare,
                                       ORIGINAL="DAWLAB_WINDOWS_DATA_HOME")
                if api.plan(*rows)["compatible"]:
                    summary, env, _ = pair.select(args, parent, base, stub, None)
                    self.assertNotIn("WINEPREFIX", env)
                    self.assertEqual(summary["runtime"]["WINELOADER"], rows[0]["wine"])
                else:
                    with self.assertRaisesRegex(ValueError, "Нужен один Wine"):
                        pair.select(args, parent, base, stub, None)

    def test_modified_files(self):
        env = dict(self.prepare("AB"), WINEPREFIX="/lab/pfx A")
        args = sandbox(self.root, env)[:-1] + ["/lab/router/wine", "--version"]
        for file in ("pfx A/drive_c/Program Files/Keys.dll", "runtime A/bin/wineserver"):
            artifact = self.root / file
            saved = artifact.read_bytes()
            try:
                artifact.write_bytes(saved + b"changed")
                result = subprocess.run(args, cwd=self.root, env=self.env, capture_output=True, timeout=5, text=True)
                self.assertEqual(result.returncode, 127)
                self.assertIn("Подмена файла", result.stderr)
            finally:
                artifact.write_bytes(saved)

    def test_selection(self):
        for folder, pins in ((Path("/usr/lib"), RELEASE), (WORK / "bridge-upgrade/windows-3/runtime/yabridge", DEVELOPMENT)):
            pinned(Path("/usr/bin/yabridge-host.exe") if pins == RELEASE else folder / "yabridge-host.exe", HOST)
            lib = "libyabridge-vst2.so"
            (self.root / "data/yabridge" / lib).write_bytes(pinned(folder / lib, pins[0]))
            for name in ("left", "right"):
                (self.root / name / "Keys.so").write_bytes(pinned(folder / "libyabridge-chainloader-vst2.so", pins[1]))
            for mapping, slots in (("AB", "A"), ("AB", "B"), ("AB", "AB"), ("BA", "AB")):
                with self.subTest(bridge=folder.name, mapping=mapping, slots=slots):
                    self.check_run(mapping, slots)

    def prepare(self, mapping):
        reports = [report(slot, runtime) for slot, runtime in zip("AB", mapping)]
        (self.root / "profiles.json").write_text(json.dumps(reports))
        files = {f: sha((self.root / Path(f).relative_to("/lab")).read_bytes()) for row in reports
                 for f in (row["wine"], row["wine"] + "server", row["prefix"] + "/drive_c/Program Files/Keys.dll")}
        (self.root / "pins.json").write_text(json.dumps(files))
        return dict(self.settings, LAB_PIN=api.bind(reports, files))

    def test_reject(self):
        for change in (dict(WINEPREFIX="/lab/unknown"), dict(WINELOADER="/foreign"),
                       dict(WINESERVER="/foreign"), dict(LAB_PIN="0" * 64)):
            env = dict(self.prepare("AB"), WINEPREFIX="/lab/pfx A")
            env.update(change)
            args = sandbox(self.root, env)[:-1] + ["/lab/router/wine", "--version"]
            result = subprocess.run(args, cwd=self.root, env=self.env, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 127, result.stderr)
            self.assertFalse(result.stdout)

    def check_run(self, mapping, slots):
        env = self.prepare(mapping)
        proc = subprocess.run(sandbox(self.root, env) + [slots], cwd=self.root, env=self.env,
                              capture_output=True, text=True, timeout=6, stdin=subprocess.DEVNULL)
        self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
        lines = proc.stdout.splitlines()
        tag, pid = lines.pop(0).split("\t")
        self.assertEqual(tag, "parent")
        expected = []
        for slot in slots:
            prefix = "/lab/pfx " + slot
            runtime = mapping["AB".index(slot)]
            base = "/lab/runtime " + runtime + "/bin"
            for mode in ("version", "host"):
                host = mode == "host"
                expected.append("\t".join(["mock-" + runtime, mode, pid, prefix, base + "/wine",
                    base + "/wineserver", "/lab/data/yabridge" if host else "-",
                    "dxgi=n" if runtime == "B" else "-", base,
                    prefix + "/drive_c/Program Files/Keys.dll" if host else "-", pid if host else "-"]))
        self.assertCountEqual(lines, expected)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(add_help=False)
    cli.add_argument("--work", type=Path)
    known, rest = cli.parse_known_args()
    WORK = known.work.resolve(strict=True) if known.work else None
    unittest.main(argv=[sys.argv[0], *rest])
