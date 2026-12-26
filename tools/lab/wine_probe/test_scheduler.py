#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic task data and logs only. No live /proc or external process access."""
import argparse
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch


def module(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


runner = module("runner")
observer = module("observer")
series = module("series")
fixture = module("test_series")
WORK = None


def task(pid, tid, policy, priority, nice):
    folder = pid / "task" / str(tid)
    folder.mkdir(parents=True)
    # Linux stat line with spaces and a closing parenthesis inside comm.
    fields = ["S"] + ["0"] * 49
    fields[16] = str(nice)
    fields[37] = str(priority)
    fields[38] = str(policy)
    (folder / "stat").write_text(f"{tid} (hidden ) task) " + " ".join(fields) + "\n")


def fake_proc(root, count):
    task(root / "71", 71, 0, 0, 0)
    task(root / "71", 72, 0, 0, 0)
    for i in range(count):
        folder = root / str(90 + i)
        task(folder, 90 + i, 0, 0, 3)
        task(folder, 900 + i, 1, 21, -2)
        (folder / "maps").write_text(f"region {observer.MODULE}\n" * 4)
    task(root / "55", 55, 2, 10, 0)
    (root / "55/maps").write_text("region /unrelated/service\n")


class SchedulerTest(unittest.TestCase):
    def setUp(self):
        if WORK is None:
            self.skipTest("supply --work")
        base = tempfile.TemporaryDirectory(dir=WORK, prefix="lab-scheduler-")
        self.addCleanup(base.cleanup)
        self.root = Path(base.name)
        self.proc = self.root / "proc"
        fake_proc(self.proc, 4)

    def test_only_aggregate_groups(self):
        summary = observer.snapshot(self.proc, 71)
        series.check_snapshot(summary)
        self.assertEqual(summary["loader"]["groups"][0]["threads"], 2)
        self.assertEqual(summary["hosts"]["processes"], 4)
        self.assertEqual(summary["hosts"]["groups"], [
            {"raw_policy": 0, "policy": "OTHER", "priority": 0, "nice": 3, "threads": 4},
            {"raw_policy": 1, "policy": "FIFO", "priority": 21, "nice": -2, "threads": 4}])
        for private in ("hidden", "task", "pid", "71", "900", "service", "RR"):
            self.assertNotIn(private, json.dumps(summary))

    def test_missed_tasks_and_maps(self):
        (self.proc / "90/task/900/stat").write_text("exited")
        (self.proc / "55/maps").unlink()
        summary = observer.snapshot(self.proc, 71)
        self.assertEqual(summary["hosts"]["missed"], 1)
        self.assertEqual(summary["unreadable_maps"], 1)
        self.assertFalse(series.snapshot_complete({"thread_snapshot": summary, "confirmed_mode": "isolated"}))

    def test_no_sampling_when_disabled(self):
        child = Mock(pid=71)
        child.poll.return_value = None
        child.wait.return_value = 0
        with patch.object(observer, "sample", side_effect=AssertionError), \
                patch.object(observer, "snapshot", wraps=observer.snapshot) as snap:
            status, records, result = observer.observe(child, io.BytesIO(), self.proc, None, False)
            self.assertEqual((status, records, result), (0, [], None))
            child.poll.assert_not_called()
            snap.assert_not_called()
            gate = io.BytesIO()
            status, records, result = observer.observe(child, io.BytesIO(b"LAB_SNAPSHOT_READY\n"), self.proc, gate, False)
            self.assertEqual((status, records, result["phase"]), (0, [], "after_warmup"))
            self.assertEqual(gate.getvalue(), b"ok\n")
            snap.assert_called_once_with(self.proc, 71)
            self.assertEqual(child.poll.call_count, 1)

    def test_flags_do_not_change_mounts(self):
        base = runner.sandbox(self.root, "shared", 128, 128)
        cmd = runner.sandbox(self.root, "shared", 128, 128, no_pss=True, thread_snapshot=True)
        for key in ("LAB_THREAD_SNAPSHOT", "LAB_NO_PSS"):
            index = cmd.index(key)
            self.assertEqual(cmd[index-1:index+2], ["--setenv", key, "1"])
            del cmd[index-1:index+2]
        self.assertEqual(base, cmd)
        self.assertNotIn("--bind", cmd)

    def make_series(self, name, seed, no_pss, take_snapshot):
        directory = self.root / name
        info = fixture.make_report(directory, seed=seed, empty=no_pss)
        info["observation"] = {"pss": not no_pss, "thread_snapshot": take_snapshot}
        for row in info["runs"]:
            mode = row["confirmed_mode"]
            log = directory / f"01-{row['order']}-{mode}.log"
            text = log.read_text()
            if take_snapshot:
                proc = self.root / (name + mode)
                fake_proc(proc, 4 if mode == "isolated" else 1)
                snapshot = observer.snapshot(proc, 71)
                text = text.replace("LAB_WINDOW_BEGIN", "LAB_SNAPSHOT_READY\nLAB_WINDOW_BEGIN")
                text += "LAB_SCHEDULER " + json.dumps(snapshot) + "\n"
            if no_pss:
                text += "LAB_PSS_DISABLED\n"
            log.write_text(text)
            row.update(runner.observations(text, mode, no_pss=no_pss, thread_snapshot=take_snapshot))
        fixture.save(directory / "report.json", info)
        return directory

    def test_separate_controls_for_every_observation_mode(self):
        paths = [self.make_series(str(i), i * 10, bool(i & 1), bool(i & 2)) for i in range(4)]
        report = series.analyze(paths)
        self.assertEqual(len(report["groups"]), 4)
        self.assertEqual(len(report["pss_controls"]), 4)
        self.assertTrue(all(c["finish_p999_on_minus_off_ns"] == 0 for c in report["pss_controls"]))
        for g in report["groups"]:
            if not g["observation"]["pss"]:
                self.assertIn("pss_disabled", g["limitations"])
                self.assertNotIn("sparse_pss", g["limitations"])
                self.assertIsNone(g["median_paired_delta_shared_minus_isolated"]["hosts_pss_peak_kib"])
            if g["observation"]["thread_snapshot"]:
                self.assertTrue(all(series.snapshot_complete(r) for r in g["runs"]))
        text = series.markdown(report)
        self.assertIn("FIFO", text)
        self.assertIn("Контроль нагрузки наблюдателя", text)
        self.assertNotIn("hidden", text)

    def test_reject_unmatched_control_policies(self):
        on = self.make_series("on", 10, False, False)
        off = self.make_series("off", 20, True, False)
        path = off / "01-1-isolated.json"
        raw = json.loads(path.read_text())
        info = json.loads((off / "report.json").read_text())
        raw["scheduler_after"]["nice"] = info["runs"][0]["scheduler_after"]["nice"] = 1
        fixture.save(path, raw)
        fixture.save(off / "report.json", info)
        self.assertTrue(all(row["excluded"] for row in series.analyze([on, off])["pss_controls"]))

    def test_snapshot_evidence_must_match(self):
        target = self.make_series("check", 10, True, True)
        path = target / "01-1-isolated.log"
        text = path.read_text()
        for old, new in [("LAB_SNAPSHOT_READY", "LAB_WINDOW_BEGIN"), ("LAB_PSS_DISABLED", ""),
                         ('"threads": 4', '"threads": 5'), ('"priority": 21', '"priority": 0'),
                         ('"policy": "FIFO"', '"policy": "FIFO", "pid": 71'),
                         ('"after_warmup"', '"during"'), ("LAB_OBSERVER []", "LAB_OBSERVER [{}]")]:
            with self.subTest(old=old):
                path.write_text(text.replace(old, new))
                with self.assertRaises(ValueError):
                    series.analyze([target])
        path.write_text(text)
        summary = json.loads((target / "report.json").read_text())
        summary["runs"][0]["thread_snapshot"]["loader"]["groups"][0]["threads"] = 3
        fixture.save(target / "report.json", summary)
        with self.assertRaises(ValueError):
            series.analyze([target])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    WORK = parser.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
