#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Время ответа GTK после короткой записи на Dummy в частном Xvfb.

Space → уведомление inotify о публикации Studio.pending → клавиша метронома
→ наблюдение включённой кнопки через XGetImage. Отдельно измеряется та же
кнопка до записи. Это задержки внешнего наблюдателя, включая X11, опрос
и планирование потоков. Они не показывают длительность блокировки GTK,
окончание работы всех потоков или момент физической записи на диск.

Все исходные регионы лежат в активном плейлисте записываемой дорожки
начиная с 60 с. Захват добавляет один регион за проход. trial=0 — прогрев.
В CSV значения в мкс. baseline_us измеряет переключение до записи,
stop_pending_us — от команды Space до уведомления inotify об итоговом XML,
pending_key_us — паузу наблюдателя перед отправкой grave, key_visible_us —
от grave до видимого включения метронома, stop_visible_us — весь интервал.
С --early-key одиночная команда grave следует сразу за Space. В early.csv
stop_key_us заменяет pending_key_us. Отсчёт stop_key_us, stop_pending_us
и stop_visible_us начинается от Space. Отклик кнопки и публикация файла
наблюдаются независимо, в любом порядке. Это отклик на конкретную команду.
Проверка содержимого XML и WAV выполняется после измерения каждого прохода.
Выход измеряется отдельно от отправки Ctrl+Q до завершения процесса.
quit_config_us отмечает первую публикацию config после Ctrl+Q. Это косвенный
признак начала выхода. Если превышен лимит, quit_exit_us остаётся пустым,
observed_us даёт нижнюю границу. Все времена в мкс. В режиме записи --csv
создаёт ещё и файл *.exit.csv, в режиме --load-only сохраняет только выход.
Требуются Linux с pidfd, bwrap, Xvfb, XTest и стандартная раскладка test_gui.py.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
import copy
import csv
import ctypes as c
import os
from pathlib import Path
import select
import shutil
import statistics
import struct
import sys
import tempfile
import threading
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
PENDING = SESSION.with_suffix(".pending")
OPTIONS = Path("/test/options")
CONFIG = Path("/test/home/.config/dawlab9")
EXIT_COLUMNS = ("initial", "takes", "quit_config_us", "quit_exit_us", "observed_us",
                "status", "returncode")
COLUMNS = ("initial", "trial", "regions_after", "baseline_us", "stop_pending_us",
           "pending_key_us", "key_visible_us", "stop_visible_us")
EARLY_COLUMNS = ("initial", "trial", "regions_after", "baseline_us", "stop_key_us",
                 "stop_pending_us", "key_visible_us", "stop_visible_us")
clock = time.monotonic_ns
STARTUP_POLLS = 750  # 90 seconds to build the editor views with 10000 active regions


def prepare():
    # Like bench_stop.make_fixture: one shared source, off-screen 100 ms
    # clips after the first minute. Use the same playlist for the real takes.
    count = int(OPTIONS.read_text().split()[0])
    xml = ET.parse(SESSION)
    counter = int(xml.getroot().get("id-counter"))
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    origin = xml.find("Playlists/Playlist[@name='Этюд.1']")
    original = origin.find("Region")
    origin.remove(original)
    target = xml.find("Playlists/Playlist[@name='Ника.1']")
    for i in range(count):
        node = copy.deepcopy(original)
        counter += 1
        node.set("id", str(counter))
        node.set("name", f"Signal.{i + 1}")
        node.set("length", f"a{ticks // 10}@a{60 * ticks + i * (ticks // 10)}")
        target.append(node)
    xml.getroot().set("id-counter", str(counter))
    xml.find("Locations/Location[@flags='IsSessionRange']").set("end", f"a{60*ticks + count*(ticks//10)}")
    xml.write(SESSION, encoding="utf-8", xml_declaration=True)


@contextmanager
def watch(path):
    libc = c.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
    if fd < 0:
        raise OSError(c.get_errno(), "inotify_init1")
    try:
        if libc.inotify_add_watch(fd, os.fsencode(path), 0x80) < 0:  # IN_MOVED_TO
            raise OSError(c.get_errno(), f"inotify_add_watch {path}")
        yield fd
    finally:
        os.close(fd)


def renamed(fd, filename):
    data = os.read(fd, 65536)
    now = clock()
    pos = 0
    while pos < len(data):
        _, _, _, size = struct.unpack_from("iIII", data, pos)
        pos += 16
        if data[pos:pos+size].rstrip(b"\0") == filename:
            return now
        pos += size
    return None


def wait_rename(fd, filename):
    # The session is written to a temporary file and atomically renamed.
    deadline = time.monotonic() + 30
    while select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
        stamp = renamed(fd, filename)
        if stamp is not None:
            return stamp
    raise TimeoutError(filename)


def observe_early(fd, send, stop, toggle, button, on):
    # Keep Xlib on the caller thread. A synchronous XGetImage can block, so
    # read inotify independently, using the same clock for both observations.
    listening = threading.Event()

    def publication():
        listening.set()
        return wait_rename(fd, b"Studio.pending")

    with ThreadPoolExecutor(max_workers=1) as pool:
        future = pool.submit(publication)
        listening.wait()
        start = send(stop)
        sent = send(toggle)
        while button() != on:
            # The first response can include the entire pending save.
            if clock() - start > 30_000_000_000:
                raise TimeoutError("Early metronome command was not visible")
            time.sleep(.0005)
        visible = clock()
        pending = future.result()
        if pending < start:
            raise RuntimeError("Stale pending notification before Stop")
    return sent - start, pending - start, visible - sent, visible - start


def validate(path, count, takes):
    xml = ET.parse(path)
    playlist = xml.find("Playlists/Playlist[@name='Ника.1']")
    regions = playlist.findall("Region")
    assert len(regions) == count + takes, (path, count, takes, len(regions))
    captured = {s.get("id"): s.get("name") for s in xml.findall("Sources/Source[@captured-for='Ника']")}
    used = {r.get("source-0") for r in regions if r.get("source-0") in captured}
    assert len(used) == takes, (takes, captured, used)
    for sid in used:
        wav = SESSION.parent / "interchange/Studio/audiofiles" / captured[sid]
        assert wav.stat().st_size > 1024, wav


def measure_exit(proc, x, xt, d, count, takes, timeout):
    # ARDOUR_UI::finish saves config before deleting the session. A new
    # watch excludes Ctrl+S. No retry or keyboard helper's fixed sleeps.
    ctrl, q = (x.XKeysymToKeycode(d, x.XStringToKeysym(k)) for k in (b"Control_L", b"q"))
    with watch(CONFIG) as cfg, open("exit.csv", "x", newline="") as fp:
        writer = csv.writer(fp, lineterminator="\n")
        writer.writerow(EXIT_COLUMNS)
        pidfd = os.pidfd_open(proc.pid)
        try:
            config_us = ""
            start = clock()
            for code, down in ((ctrl, 1), (q, 1), (q, 0), (ctrl, 0)):
                xt.XTestFakeKeyEvent(d, code, down, 0)
            x.XFlush(d)
            deadline = start + int(timeout * 1e9)
            while True:
                ready = select.select([cfg, pidfd], [], [], max(0, deadline - clock()) / 1e9)[0]
                seen = clock()
                if cfg in ready:
                    event = renamed(cfg, b"config")
                    if event and config_us == "":
                        config_us = (event - start) // 1000
                        print("QUIT_CONFIG", count, config_us, flush=True)
                if pidfd in ready or not ready:
                    break
            elapsed = (seen - start) // 1000
            rc = proc.wait() if pidfd in ready else None
            status = "timeout" if rc is None else "ok" if rc == 0 else "error"
            row = (count, takes, config_us, elapsed if rc is not None else "", elapsed, status, rc)
            writer.writerow(row)
            fp.flush()
            print("EXIT", dict(zip(EXIT_COLUMNS, row)), flush=True)
            if rc is None:
                raise TimeoutError(f"Ctrl+Q: {timeout}s, config observed: {config_us != ''}")
            if rc:
                raise RuntimeError(f"GUI returned {rc}")
        finally:
            os.close(pidfd)


def exercise(proc, x, xt, d, key):
    initial, passes, limit, *mode = OPTIONS.read_text().split()
    early = mode == ["early"]
    count, takes = int(initial), int(passes)
    root = x.XDefaultRootWindow(d)
    toggle = x.XKeysymToKeycode(d, x.XStringToKeysym(b"grave"))
    stop = x.XKeysymToKeycode(d, x.XStringToKeysym(b"space"))

    def send(code):
        stamp = clock()
        xt.XTestFakeKeyEvent(d, code, 1, 0)
        xt.XTestFakeKeyEvent(d, code, 0, 0)
        x.XFlush(d)
        return stamp

    def button():
        # Metronome icon, Russian default layout, Xvfb 1920x1080x24.
        img = x.XGetImage(d, root, 27, 34, 19, 25, c.c_ulong(-1), 2)
        assert img
        try:
            return c.string_at(img.contents.data, 19 * 25 * 4)
        finally:
            x.XDestroyImage(img)

    def toggle_to(target):
        start = send(toggle)
        while button() != target:
            if clock() - start > 3_000_000_000:
                raise TimeoutError("Metronome failed to change")
            time.sleep(.0005)
        return start, clock()

    # Editor::first_idle can still be building region views behind a modal
    # dialog after the playhead appears. The empty third track is flat across
    # this strip only after the dialog, centred on the pointer, disappears.
    deadline = time.monotonic() + 90
    while True:
        img = x.XGetImage(d, root, 1120, 674, 480, 1, c.c_ulong(-1), 2)
        assert img
        try:
            row = c.string_at(img.contents.data, 480 * 4)
        finally:
            x.XDestroyImage(img)
        if row.count(row[:4]) >= 475:  # allow the blue edit-point line
            break
        if time.monotonic() > deadline:
            raise TimeoutError("Waiting for region views")
        time.sleep(.1)
    time.sleep(.2)

    def check_editor():
        # A metronome *toggle* dirties the session even when restored.
        # Require hover highlighting to appear and disappear without clicking.
        normal = button()
        for px, py, hover in ((36, 46, True), (1355, 678, False)):
            xt.XTestFakeMotionEvent(d, -1, px, py, 0)
            x.XFlush(d)
            deadline = time.monotonic() + 5
            while (button() != normal) != hover:
                if time.monotonic() > deadline:
                    raise TimeoutError(f"Waiting for metronome hover={hover}")
                time.sleep(.005)

    if not takes:
        validate(SESSION, count, 0)
        check_editor()
        measure_exit(proc, x, xt, d, count, 0, float(limit))
        return

    # Arm the first mono input by clicking its red record-enable button.
    xt.XTestFakeMotionEvent(d, -1, 252, 316, 0)
    for down in (1, 0):
        xt.XTestFakeButtonEvent(d, 1, down, 0)
        x.XFlush(d)
        time.sleep(.1)
    xt.XTestFakeMotionEvent(d, -1, 1355, 678, 0)
    x.XFlush(d)
    off = button()
    key("grave")
    time.sleep(.2)
    on = button()
    assert off != on, "Metronome button calibration failed"
    toggle_to(off)

    filename = "early.csv" if early else "times.csv"
    with watch(SESSION.parent) as fd, open(filename, "x", newline="") as fp:
        writer = csv.writer(fp, lineterminator="\n")
        writer.writerow(EARLY_COLUMNS if early else COLUMNS)
        for trial in range(takes):
            time.sleep(.2)
            assert button() == off
            base, ready = toggle_to(on)
            toggle_to(off)
            # The stock non-latching mode saves an initial pending file at
            # arm time. With 10000 regions this alone can take over a second.
            key("Shift_L+space")
            wait_rename(fd, b"Studio.pending")
            time.sleep(.4)
            assert button() == off
            while select.select([fd], [], [], 0)[0]:
                os.read(fd, 65536)  # discard the pre-roll save(s)
            if early:
                durations = observe_early(fd, send, stop, toggle, button, on)
            else:
                start = send(stop)
                pending = wait_rename(fd, b"Studio.pending")
                sent, visible = toggle_to(on)
                durations = pending-start, sent-pending, visible-sent, visible-start
            toggle_to(off)
            validate(PENDING, count, trial + 1)
            row = [count, trial, count + trial + 1]
            row.extend(ns // 1000 for ns in (ready-base, *durations))
            writer.writerow(row)
            fp.flush()
            print("TRIAL", *row, flush=True)
    # The .ardour rename precedes history, pending cleanup and UI state.
    # Require the later config save and a full button round trip before quit.
    with watch(SESSION.parent) as fd, watch(CONFIG) as cfg:
        key("Control_L+s")
        wait_rename(fd, b"Studio.ardour")
        wait_rename(cfg, b"config")
    validate(SESSION, count, takes)
    assert not PENDING.exists()
    check_editor()
    measure_exit(proc, x, xt, d, count, takes, float(limit))


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from test_gui import run_isolated
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("studio", type=Path)
    parser.add_argument("--regions", nargs="+", type=int, default=[10, 1000, 10000])
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--repeats", type=int, default=4, help="Число записей после прогрева")
    modes.add_argument("--load-only", action="store_true", help="Загрузить сессию и выйти без записи и Ctrl+S")
    parser.add_argument("--early-key", action="store_true", help="Отправить grave сразу после Space")
    parser.add_argument("--quit-timeout", type=float, default=90, help="Лимит ожидания выхода в секундах")
    parser.add_argument("--keep", type=Path, help="Новый каталог для временных сессий и журналов")
    parser.add_argument("--csv", type=Path, help="Новый файл с исходными измерениями, включая прогрев")
    args = parser.parse_args()
    if not 1 <= args.repeats <= 10 or any(not 1 <= r <= 10000 for r in args.regions):
        parser.error("1–10 repeats, 1–10000 regions")
    if args.load_only and args.early_key:
        parser.error("--early-key требует запись, уберите --load-only")
    if not 0 < args.quit_timeout <= 90:
        parser.error("0 < --quit-timeout <= 90")
    if len(set(args.regions)) != len(args.regions):
        parser.error("Укажите каждый размер сессии один раз")
    if args.keep:
        args.keep.mkdir(mode=0o700)
    takes = 0 if args.load_only else args.repeats + 1
    outputs = {"exit.csv": (args.csv, EXIT_COLUMNS)}
    if takes:
        filename = "early.csv" if args.early_key else "times.csv"
        columns = EARLY_COLUMNS if args.early_key else COLUMNS
        print("TRIAL", *columns, flush=True)
        outputs[filename] = (args.csv, columns)
        if args.csv:
            outputs["exit.csv"] = (args.csv.with_suffix(".exit.csv"), EXIT_COLUMNS)

    with ExitStack() as stack:
        writers = {}
        if args.csv:
            for path, _ in outputs.values():
                if path.exists():
                    parser.error(f"Уже существует {path}")
            for name, (path, fields) in outputs.items():
                fp = stack.enter_context(path.open("x", newline="", buffering=1))
                writers[name] = csv.DictWriter(fp, fieldnames=fields, lineterminator="\n")
                writers[name].writeheader()

        for initial in args.regions:
            if args.keep:
                folder = args.keep / str(initial)
                folder.mkdir()
            else:
                folder = Path(tempfile.mkdtemp(prefix="gtk-stop-"))
            try:
                mode = " early" if args.early_key else ""
                (folder/"options").write_text(f"{initial} {takes} {args.quit_timeout}{mode}")
                try:
                    run_isolated(args.studio.resolve(), folder.resolve(), Path(__file__).resolve(), timeout=480)
                finally:
                    # Even a failed GUI shutdown must preserve every completed take.
                    for name, writer in writers.items():
                        if (folder/name).is_file():
                            with (folder/name).open(newline="") as fp:
                                writer.writerows(csv.DictReader(fp))
                if takes:
                    with (folder/filename).open(newline="") as fp:
                        case = list(csv.DictReader(fp))
                    assert [int(r["trial"]) for r in case] == list(range(takes))
                    print(f"{initial} регионов, медиана по {args.repeats} проходам без прогрева, мс")
                    for metric in columns[3:]:
                        middle = statistics.median(int(row[metric]) for row in case[1:])
                        print(f"  {metric[:-3]} {middle / 1000:.3f}", flush=True)
            except BaseException:
                print(f"Сохранены измерения и журналы в {folder}", file=sys.stderr)
                raise
            if not args.keep:
                shutil.rmtree(folder)
