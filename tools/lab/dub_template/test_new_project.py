#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the packaged GTK and CLI project creators, then reopen with isolated Dummy."""
import argparse
import base64
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import time
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
KIT = Path("/tmp/Переносной комплект")
PROJECTS = Path("/tmp/Новые проекты")
BOX = Path("/box")
LAUNCHED = Path("/tmp/launched")
SRT = """1
00:00:00,000 --> 00:00:01,000
Первая строка.

2
00:00:02,000 --> 00:00:03,000
Ответ.
"""
LUA = """local name = arg[1]
assert(load_session("/work/" .. name, name))
assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
assert(Session:sample_rate() == 48000 and Session:name() == name)
for route in Session:get_routes():iter() do
    assert(not route:input():physically_connected())
    assert(not route:output():physically_connected())
end
assert(Session:save_state("") == 0)
close_session()
print("REOPENED")
"""


def check(value, reason):
    if not value:
        raise RuntimeError(reason)


def reopen(gen, name, raw=None, patterns=()):
    project = PROJECTS / name
    session = project / (name + ".ardour")
    before = session.read_bytes()
    check(list(f for f in project.rglob("*") if f.is_file()) == [session], "Unexpected sidecar")
    check((project / "interchange" / name / "audiofiles").is_dir(), "Wrong interchange name")
    lua = Path("/tmp/check.lua")
    lua.write_text(LUA)
    root, args = gen.sandbox(BOX, None, "reopen")
    scratch = Path("/tmp/reopened")
    shutil.copytree(project, scratch / name)
    args += ["--bind", scratch, "/work", "--ro-bind", lua, "/check.lua", "--chdir", "/work",
             "--", root + "/bin/ardour9-lua", "--", "/check.lua", name]
    run = sp.run(args, stdin=sp.DEVNULL, capture_output=True, timeout=60, text=True)
    check(run.returncode == 0 and "REOPENED" in run.stdout.splitlines(), run.stdout + run.stderr)
    replay = (scratch / name / session.name).read_bytes()
    check(before == session.read_bytes(), "Original session was rewritten")
    identity = ET.fromstring(before).get("uuid")
    for data in (before, replay):
        xml = ET.fromstring(data)
        check(xml.get("name") == name and xml.get("uuid") == identity and identity, "Session identity changed")
        check(xml.find(".//ExtConnection[@other]") is None, "Hardware destination")
        if name == "Пустая":
            check([r.get("name") for r in xml.findall("Routes/Route")] == ["Master"], "Nonempty session")
        else:
            gen.verify_xml(data)
        node = xml.find("Extra/DAWLabSubtitles")
        if raw is not None:
            check(b"".join(base64.b64decode(c.text, validate=True) for c in node.findall("Chunk")) == raw,
                  "Changed subtitle data")
            check([t.get("pattern") for t in node.findall("Track")] == list(patterns), "Wrong role filters")
            for actor, track in zip(gen.ACTORS, node.findall("Track")):
                check(track.get("id") == xml.find(f"Routes/Route[@name='{actor}']").get("id"), "Wrong track ID")
        else:
            check(node is None, "Unexpected subtitles")
    print("PASS  Dummy reopen + save", name, flush=True)
    return identity


def inside():
    check(HERE == Path("/driver") and os.getenv("HOME") == "/tmp/home" and os.getenv("DISPLAY", "").startswith(":"),
          "Run through bwrap")
    sys.path.insert(0, str(HERE))
    import prepare
    gen = prepare.gen
    prepare.prepare(BOX, KIT)
    (KIT / "lib").symlink_to(BOX / "lib")
    # A launch stub proves that even a rapid second Create click cannot launch the DAW.
    (KIT / "start.sh").write_text('#!/bin/sh\nprintf "%s" "$1" > /tmp/launched\n')
    (KIT / "start.sh").chmod(0o755)
    PROJECTS.mkdir()
    cmd = [KIT / "bin/dawlab-new-project", "--cli", "--folder", PROJECTS, "--name"]
    src = Path("/tmp/Без имён.srt")
    raw = b"\xff\xfe" + SRT.encode("utf-16le")
    src.write_bytes(raw)
    for more in (["Пустая", "--empty"], ["Чистая"], ["Без ролей", "--subtitles", src]):
        sp.run(cmd + more, check=True, timeout=20)
    (PROJECTS / "Занято").mkdir()
    (PROJECTS / "Ссылка").symlink_to("/missing")
    for more in (["Занято"], ["Ссылка"], ["../вне"], ["a:b"], ["Пустая"], ["Мимо", "--subtitles", src,
               "--roles", "Ника", "Ян"], ["Конфликт", "--empty", "--subtitles", src]):
        bad = sp.run(cmd + more, capture_output=True, timeout=15)
        check(bad.returncode != 0, f"Accepted invalid project {more}")
    check(not any((PROJECTS / "Занято").iterdir()) and (PROJECTS / "Ссылка").is_symlink(), "Replaced output")
    check(not (PROJECTS / "Мимо").exists() and src.read_bytes() == raw, "Failed import changed files")
    src.unlink()
    sys.path.insert(0, str(KIT / "share/dawlab/new-project"))
    sys.modules.pop("generate", None)
    import new_project
    late = PROJECTS / "Поздняя коллизия"
    late.mkdir()
    inode = late.stat().st_ino
    scratch = Path("/tmp/unpublished")
    scratch.mkdir()
    try:
        new_project.publish(scratch, late)
        raise RuntimeError("Replaced a concurrent empty project")
    except FileExistsError:
        check(late.stat().st_ino == inode and scratch.is_dir(), "Replaced a concurrent output")
    win = new_project.window()
    from gi.repository import Gtk

    def wait(predicate):
        deadline = time.monotonic() + 10
        while not predicate():
            while Gtk.events_pending():
                Gtk.main_iteration_do(False)
            check(time.monotonic() < deadline, status.get_text())
            time.sleep(.02)

    layout = win.get_child()
    _, grid, status, actions = layout.get_children()
    buttons = {b.get_label(): b for b in actions.get_children()}
    submit, launch = buttons["Создать проект"], buttons["Открыть в DAW Lab"]
    name = "Голоса & фон"
    grid.get_child_at(1, 0).set_text(name)
    grid.get_child_at(1, 1).set_filename(str(PROJECTS))
    wait(lambda: submit.get_sensitive())
    kind = grid.get_child_at(1, 2)
    kind.set_active(1)
    files = grid.get_child_at(1, 4)
    check(not files.get_sensitive(), "Empty template accepts subtitles")
    kind.set_active(0)
    chooser = files.get_children()[0]
    ass = Path("/tmp/Роли.ass")
    sample = (HERE / "two_roles.ass").read_bytes()
    ass.write_bytes(sample)
    chooser.set_filename(str(ass))
    chooser.emit("file-set")
    wait(lambda: grid.get_sensitive())
    check(grid.get_child_at(1, 5).get_active() and "4" in status.get_text(), status.get_text())
    for y, role in enumerate(reversed(gen.ACTORS), 6):
        grid.get_child_at(1, y).set_text(role)
    submit.clicked()
    wait(lambda: launch.get_visible() or grid.get_sensitive())
    check(launch.get_visible() and "Ника 2" in status.get_text(), status.get_text())
    submit.clicked()
    check(not LAUNCHED.exists(), "Implicit DAW launch")
    launch.clicked()
    wait(LAUNCHED.exists)
    check(LAUNCHED.read_text() == str(PROJECTS / name / (name + ".ardour")), "Wrong launch path")
    check(ass.read_bytes() == sample, "Source changed")
    ass.unlink()
    print("PASS  GTK 3 preview, roles, explicit Open and CLI collision checks", flush=True)
    ids = {reopen(gen, "Пустая"), reopen(gen, "Чистая"), reopen(gen, "Без ролей", raw, ("", "")),
           reopen(gen, name, sample, [gen.literal(role) for role in reversed(gen.ACTORS)])}
    check(len(ids) == 4, "Duplicate project IDs")


def run(box):
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--proc", "/proc",
            "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/tmp/home", "--tmpfs", "/run", "--chdir", "/tmp",
            "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc/fonts", "/etc/fonts", "--symlink", "usr/bin", "/bin",
            "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64", "--ro-bind", HERE, "/driver",
            "--ro-bind", box, BOX, "--tmpfs", BOX / "lib/ardour9/backends"]
    dummy = Path("lib/ardour9/backends/libdummy_audiobackend.so")
    args += ["--ro-bind", box / dummy, BOX / dummy]
    for tool in ("xvfb-run", "Xvfb"):
        check(shutil.which(tool), f"Missing {tool}")
        args += ["--ro-bind", shutil.which(tool), "/xbin/" + tool]
    for key, value in dict(HOME="/tmp/home", PATH="/xbin:/usr/bin", LANG="C.UTF-8", NO_AT_BRIDGE="1",
                           GDK_BACKEND="x11", GSETTINGS_BACKEND="memory", GTK_IM_MODULE="simple").items():
        args += ["--setenv", key, value]
    args += ["--", "xvfb-run", "-a", "-s", "-screen 0 1280x900x24 -nolisten tcp",
             "python3", "-IB", "/driver/test_new_project.py", "--inside"]
    sp.run(args, check=True, timeout=160)


if __name__ == "__main__":
    if sys.argv[1:] == ["--inside"]:
        inside()
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        parser.add_argument("--box", type=Path, required=True)
        run(parser.parse_args().box.resolve(strict=True))
