#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic stdio tests. The only live test owns its Linux pipes and child reader."""
import argparse
import io
import json
import mmap
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch
import importlib.util

spec = importlib.util.spec_from_file_location("f", Path(__file__).with_name("test_breakdown.py"))
f = importlib.util.module_from_spec(spec)
spec.loader.exec_module(f)
tool = f.module("stdio_control")
obs = f.module("stdio_observer")
WORK = None

READER = """
import os, select, socket, sys
ep = select.epoll()
a, b = socket.socketpair()
ep.register(a, select.EPOLLIN)
pipes = list(map(int, sys.argv[1:]))
for fd in pipes:
    ep.register(fd, select.EPOLLIN)
os.write(1, b'R')
events = ep.poll(8)
if len(events) != 1 or os.read(events[0][0], 1) != b'A':
    sys.exit(1)
os.write(1, b'D')
sys.exit(0 if os.read(0, 1) == b'!' else 2)
"""

# The private event counter is drained only by the parent. The epoll
# listener never reads it, never touches the idle pipe and writes no log.
QUIET = """
import mmap, os, select, sys
ctl, pipe, event = map(int, sys.argv[1:])
ack = mmap.mmap(ctl, 1)
ep = select.epoll()
ep.register(pipe, select.EPOLLIN)
ep.register(event, select.EPOLLIN | select.EPOLLET)
os.write(1, b'R')
for n in range(1, 33):
    seen = ep.poll(5)
    if len(seen) != 1 or seen[0][0] != event:
        sys.exit(1)
    ack[0] = n
sys.exit(0 if os.read(0, 1) == b'!' else 2)
"""


def simulated(root, mode):
    root.mkdir()
    target, log = root / "direct", root / "stderr"
    log.write_text("loader")
    target.write_text("file")
    sample = f.fake_snapshot(root, "isolated")
    if mode == "pipes":
        f.task(root, 119, 122, "wine-stdio", "/probe/host")
        tree = root / "119/task/122"
        (tree / "io").write_text("rchar: 0\nwchar: 0\nsyscr: 0\nsyscw: 0\n")
        (tree / "wchan").write_text("ep_poll")
        sample = f.observer.snapshot(root, 119, "isolated")
    reader = root / "119/fd"
    reader.mkdir()
    for i in range(8):
        item = root / str(300 + i//2) / "fd" / str(1 + i%2)
        item.parent.mkdir(exist_ok=True)
        if mode == "pipes":
            os.mkfifo(item)
            os.link(item, reader / str(i + 10))
        else:
            os.link(target, item)
    child = Mock(pid=119, stdout=io.BytesIO(b"LWD"+f.payload()), stdin=io.BytesIO())
    child.wait.return_value = 0
    with patch.object(f.observer, "snapshot", return_value=sample):
        payload, info = obs.observe(f.observer, child, root, target, log)
    assert child.stdin.getvalue() == b"!!!"
    return payload + json.dumps(info).encode()


class StdioTest(unittest.TestCase):
    def setUp(self):
        if not WORK:
            self.skipTest("supply --work")
        temp = tempfile.TemporaryDirectory(dir=WORK, prefix="lab-stdio-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_controlled_linux_pipes(self):
        # The reader is created here, all four local pipe ends are synthetic.
        ends = [os.pipe() for _ in range(2)]
        for pair in ends:
            for fd in pair:
                self.addCleanup(os.close, fd)
        r = [p[0] for p in ends]
        with subprocess.Popen([sys.executable, "-IB", "-c", READER, *map(str, r)],
                              cwd=self.root, pass_fds=r, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              env={"PATH":"/usr/bin:/bin"}) as child:
            try:
                self.assertEqual(child.stdout.read(1), b"R")
                proc = Path("/proc") / str(child.pid)
                (self.root / "loader").symlink_to(proc)
                (self.root / "host/fd").mkdir(parents=True)
                for i, (_, w) in enumerate(ends, 1):
                    (self.root / "host/fd" / str(i)).symlink_to(f"/proc/self/fd/{w}")
                found = obs.topology(self.root, "loader", ["host"], self.root / "none")
                self.assertEqual(found["pipes"], 2)
                self.assertEqual(found["loader_pipe_fds"], 2)
                self.assertEqual(found["watched_pipe_fds"], 2)
                self.assertEqual(found["sets_also_watching_sockets"], 1)
                before = obs.read_io(proc / "task" / str(child.pid))
                os.write(ends[1][1], b"A")
                self.assertEqual(child.stdout.read(1), b"D")
                after = obs.read_io(proc / "task" / str(child.pid))
                delta = obs.io_delta({1:before}, {1:after})
                self.assertEqual([delta[k] for k in obs.KEYS], [1, 1, 1, 1])
                child.communicate(b"!", timeout=3)
                self.assertEqual(child.returncode, 0)
            finally:
                if child.poll() is None:
                    child.kill()

    def test_configuration_and_isolation(self):
        self.assertEqual(tool.OBSERVER, tool.runner.sha(tool.HERE / "stdio_observer.py"))
        for mode in ("file", "pipes"):
            args = tool.sandbox(self.root, mode)
            self.assertIn(str(self.root / f"{mode}.toml"), args)
            self.assertIn("/probe/stdio.py", args)
            self.assertIn("--unshare-all", args)
            self.assertFalse({"--bind", "--share-net", "/home", "--dev-bind"} & set(args))
            self.assertEqual("disable_pipes" in tool.CONFIG[mode], mode == "file")
            self.assertEqual(args[-1], "isolated")
        self.assertEqual(tool.sequence(2), ["pipes", "file", "file", "pipes"])
        with self.assertRaises(ValueError):
            tool.sandbox(self.root, "shared")

    def test_quiet_pipe_event_wakes_without_stdio(self):
        ctl = os.memfd_create("lab-control")
        os.ftruncate(ctl, 1)
        read, write = os.pipe()
        event = os.eventfd(0)
        for descriptor in (ctl, read, write, event):
            self.addCleanup(os.close, descriptor)
        with mmap.mmap(ctl, 1) as ack:
            fds = (ctl, read, event)
            with subprocess.Popen([sys.executable, "-IB", "-c", QUIET, *map(str, fds)],
                                  pass_fds=fds, cwd=self.root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  env={"PATH":"/usr/bin:/bin"}) as child:
                try:
                    self.assertEqual(child.stdout.read(1), b"R")
                    tree = Path("/proc") / str(child.pid) / "task" / str(child.pid)
                    initial = obs.read_io(tree)
                    before = int((tree / "schedstat").read_text().split()[2])
                    deadline = time.monotonic() + 4
                    for n in range(1, 33):
                        os.eventfd_write(event, 1)
                        while ack[0] < n and time.monotonic() < deadline:
                            time.sleep(.001)
                        self.assertEqual(ack[0], n)
                        self.assertEqual(os.eventfd_read(event), 1)
                    after = int((tree / "schedstat").read_text().split()[2])
                    self.assertGreater(after, before)
                    self.assertIsNotNone(initial)
                    self.assertEqual(initial, obs.read_io(tree))
                    child.communicate(b"!", timeout=3)
                    self.assertEqual(child.returncode, 0)
                finally:
                    if child.poll() is None:
                        child.kill()

    def test_io_limitations(self):
        a = {1:(1, 2, 3, 4), 2:None, 3:(2, 2, 2, 2), 4:None}
        b = {1:(3, 4, 5, 6), 2:None, 3:(3, 2, 1, 4), 5:None}
        self.assertEqual(obs.io_delta(a, b), {"matched":3, "readable":1,
                                              "rchar":2, "wchar":2, "syscr":2, "syscw":2})
        info = json.loads(simulated(self.root / "pipes", "pipes")[tool.probe.LENGTH:])
        info["mode"] = "pipes"
        self.assertNotIn("unconfirmed_topology", tool.validate(info))
        info["mode"] = "file"
        self.assertIn("unconfirmed_topology", tool.validate(info))
        info["work_io"]["readable"] = 0
        self.assertIn("incomplete_stdio_tracking", tool.validate(info))
        info["work_io"]["wchar"] = 1
        with self.assertRaises(ValueError):
            tool.validate(info)

    def test_full_simulated_command(self):
        out, studio = self.root / "out", self.root / "studio"
        studio.mkdir()
        build = Mock()
        build.environment.return_value = {}
        def child(args, **kw):
            config = Path(args[args.index("/probe/wrappers/yabridge.toml")-1])
            self.assertEqual(config.read_text(), tool.CONFIG[config.stem])
            kw["stderr"].write(f.fixture.synthetic("isolated").encode())
            return Mock(stdout=simulated(self.root / config.stem, config.stem))
        with patch.object(tool.runner, "stage"), patch.object(tool.runner, "runtime", return_value=1808), \
                patch.object(tool.runner, "controls", return_value=(build, {"sha256":tool.probe.PINNED})), \
                patch.object(tool.probe, "compile_hosts"), patch.object(tool.subprocess, "run", side_effect=child), \
                patch.object(tool.subprocess, "check_output", return_value=b"LWD"+f.payload()):
            tool.run(studio, self.root / "xvfb", out, execute=True)
        rows = tool.analyze(out)
        self.assertEqual(rows[1]["stdio"][1]["topology"]["redirected"], 8)
        self.assertEqual(rows[0]["stdio"][2]["waiting_epoll_hint"], 1)
        with (out / "01-pipes.log").open("a") as log:
            log.write("changed")
        with self.assertRaises(ValueError):
            tool.analyze(out)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--work", type=Path, required=True)
    WORK = cli.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
