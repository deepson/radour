#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Create a new 48 kHz DAW Lab project from a validated, hardware-free XML template."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import re
import stat
import subprocess as sp
import sys
import tempfile
import threading
import uuid
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
BOX = HERE.parents[2]
sys.path.insert(0, str(HERE))
import generate as gen


def checked(ok, message):
    if not ok:
        raise ValueError(message)


def parse(path, roles):
    try:
        raw = gen.read_source(path)
    except RuntimeError as err:
        raise ValueError("Выберите непустой локальный ASS или SRT до 32 МиБ без символьной ссылки.") from err
    checked(path.name.isprintable(), "Переименуйте файл субтитров, убрав непечатаемые символы.")
    checked(roles is None or (len(roles) == 2 and all(gen.valid_role(r) for r in roles)),
            "Укажите обе роли так, как они записаны в субтитрах.")
    patterns = [gen.literal(role) for role in roles] if roles else []
    lib = BOX / "lib/ardour9"
    # The Rust ABI requires no running engine. Keep its dynamic dependencies
    # and search path out of the GTK process.
    result = sp.run([sys.executable, "-IB", HERE / "cue_reader.py", lib / "libardour.so"],
                    input=json.dumps(patterns).encode() + b"\n" + raw, capture_output=True,
                    env=dict(PATH="/usr/bin:/bin", LC_ALL="C.UTF-8", LD_LIBRARY_PATH=str(lib)), timeout=90)
    if result.returncode:
        reason = result.stderr.decode(errors="replace").strip()[-600:]
        if "Проверьте --roles" in reason:
            reason = reason.split("Проверьте --roles")[0] + "Проверьте имя или отключите разделение по ролям."
        raise ValueError(reason or "Не удалось прочитать субтитры.")
    report = json.loads(result.stdout)
    checked(report["total"] > 0, "В файле нет реплик.")
    return raw, patterns or ["", ""], report


def publish(src, dest):
    # RENAME_NOREPLACE protects even a competing creation of an empty directory.
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    if rename(-100, os.fsencode(src), -100, os.fsencode(dest), 1):
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err), dest)


def create(folder, name, empty=False, subtitles=None, roles=None, lead_ms=2000, modes=("region", "placeholder")):
    checked(name and name.strip() == name and not name.startswith(".") and name.isprintable()
            and not any(c in name for c in "/\\:;") and not name.lower().endswith(".ardour"),
            "Укажите название без расширения, начальной точки, пробелов по краям и знаков / \\ : ;")
    parent = folder.resolve(strict=True)
    checked(parent.is_dir() and not parent.is_relative_to(BOX),
            "Выберите папку для проектов вне каталога программы.")
    target = parent / name
    checked(not os.path.lexists(target), "Такое имя уже занято. Выберите другое название или папку.")
    checked(not (empty and subtitles) and (subtitles or roles is None),
            "Для привязки реплик нужны шаблон «Два голоса» и файл субтитров.")
    checked(0 <= lead_ms <= 30000 and len(modes) == 2 and all(m in gen.MODES for m in modes),
            "Проверьте параметры показа и опережение от 0 до 30 секунд.")
    xml = ET.parse(HERE / ("empty.xml" if empty else "two-voices.xml")).getroot()
    xml.set("name", name)
    xml.set("uuid", str(uuid.uuid4()))
    data = ET.tostring(xml, encoding="utf-8", xml_declaration=True)
    report = None
    if subtitles:
        raw, patterns, report = parse(subtitles, roles)
        data = gen.embed(data, subtitles.name, raw, patterns, lead_ms, modes)
    with tempfile.TemporaryDirectory(prefix=".dawlab-", dir=parent) as work:
        seed = Path(work) / "project"
        seed.mkdir(mode=0o700)
        for directory in ("analysis", "dead", "export", "externals", "plugins", "peaks",
                          f"interchange/{name}/audiofiles", f"interchange/{name}/midifiles"):
            (seed / directory).mkdir(mode=0o700, parents=True)
        (seed / (name + ".ardour")).write_bytes(data)
        publish(seed, target)
    return target / (name + ".ardour"), report


def message(error):
    if isinstance(error, FileExistsError):
        return "Такое имя уже занято. Выберите другое название или папку."
    if isinstance(error, PermissionError):
        return "Нет доступа. Проверьте права на файл и папку проекта."
    if isinstance(error, FileNotFoundError):
        return "Файл или папка недоступны. Проверьте выбранные пути."
    if isinstance(error, sp.TimeoutExpired):
        return "Не удалось проверить субтитры за 90 секунд."
    return str(error)


def open_with_windows(project):
    """Use only the remembered revision for this installation, without re-pinning it."""
    lib = BOX / "lib/ardour9"
    remember = lib / "dawlab-remember-windows"
    launcher = lib / "dawlab-launch-windows"
    for path in (remember, launcher):
        info = path.lstat()
        checked(path.resolve(strict=True) == path and stat.S_ISREG(info.st_mode) and
                info.st_uid in (0, os.getuid()) and not info.st_mode & (0o022 | stat.S_ISUID | stat.S_ISGID)
                and os.access(path, os.X_OK), "Проверьте файлы запуска Windows VST в комплекте.")

    def request(command):
        run = sp.run(command, cwd=BOX, stdin=sp.DEVNULL, capture_output=True, timeout=85)
        try:
            doc = json.loads(run.stdout)
        except ValueError:
            raise ValueError("Обновите помощники Windows VST в комплекте DAW Lab.") from None
        checked(isinstance(doc, dict) and doc.get("schema") == 1, "Неожиданный ответ помощника Windows VST.")
        checked(run.returncode == 0 and doc.get("ok") is True,
                str(doc.get("error", "Проверьте сохранённый профиль Windows VST."))[:400])
        return doc

    profile = request([remember, "--status"])
    checked(profile.get("remembered") is True,
            "Профиль Windows VST не сохранён. Откройте проект обычной кнопкой или настройте профиль в DAW Lab.")
    checked(profile.get("action") == "status" and profile.get("valid") is True
            and profile.get("root") == str(BOX) and re.fullmatch("[0-9a-f]{64}", str(profile.get("sha256")))
            and all(isinstance(profile.get(k), str) and profile[k].startswith("/") for k in ("wine", "prefix")),
            "Подтвердите профиль Windows VST для этой установки заново.")
    reply = request([launcher, "--wine", profile["wine"], "--prefix", profile["prefix"],
                     "--confirm-sha256", profile["sha256"], "--open-project", project])
    checked(reply.get("project") == str(project) and reply.get("sha256") == profile["sha256"]
            and reply.get("dry_run") is False and type(reply.get("pid")) is int and reply["pid"] > 0,
            "Нет подтверждения запуска. Проверьте, открылась ли DAW Lab.")


def window():
    try:
        import gi
        gi.require_version("Gtk", "3.0")
        from gi.repository import Gtk, GLib
    except (ImportError, ValueError):
        sys.exit("Для окна требуются GTK 3 и PyGObject. Командная строка доступна через --cli --help.")

    win = Gtk.Window(title="Новый проект · DAW Lab", window_position=Gtk.WindowPosition.CENTER)
    win.set_default_size(535, -1)
    win.set_border_width(20)
    layout = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
    win.add(layout)
    heading = Gtk.Label(xalign=0)
    heading.set_markup("<big><b>Новый проект</b></big>     48 кГц")
    layout.add(heading)
    grid = Gtk.Grid(column_spacing=14, row_spacing=10)
    layout.add(grid)

    def row(y, text, widget):
        grid.attach(Gtk.Label(label=text, xalign=0), 0, y, 1, 1)
        widget.set_hexpand(True)
        grid.attach(widget, 1, y, 2, 1)
        return widget

    def choice(values, active=0):
        menu = Gtk.ComboBoxText()
        for value in values:
            menu.append_text(value)
        menu.set_active(active)
        return menu

    name = row(0, "Название", Gtk.Entry(placeholder_text="Например, серия 1"))
    folder = row(1, "Папка", Gtk.FileChooserButton(title="Папка для проекта",
                                                  action=Gtk.FileChooserAction.SELECT_FOLDER))
    folder.set_local_only(True)
    folder.set_filename(str(Path.home()))
    kind = row(2, "Шаблон", choice(["Два голоса", "Пустая сессия"]))
    detail = Gtk.Label(xalign=0, wrap=True, max_width_chars=52)
    grid.attach(detail, 1, 3, 2, 1)
    sub = Gtk.FileChooserButton(title="Субтитры ASS или SRT")
    sub.set_local_only(True)
    sub.set_width_chars(28)
    filter_ = Gtk.FileFilter()
    filter_.set_name("Субтитры ASS или SRT")
    for pattern in ("*.[aA][sS][sS]", "*.[sS][rR][tT]"):
        filter_.add_pattern(pattern)
    sub.add_filter(filter_)
    clear = Gtk.Button.new_from_icon_name("edit-clear-symbolic", Gtk.IconSize.BUTTON)
    clear.set_tooltip_text("Убрать субтитры")
    files = Gtk.Box(spacing=5)
    files.pack_start(sub, True, True, 0)
    files.add(clear)
    row(4, "ASS / SRT", files)
    split = Gtk.CheckButton(label="Распределить реплики по ролям")
    grid.attach(split, 1, 5, 2, 1)
    entries, modes = [], []
    for i, actor in enumerate(gen.ACTORS):
        role = Gtk.Entry(placeholder_text="Имя роли", text=actor, hexpand=True)
        mode = choice(["На дорожке", "На полосе", "Скрыть"], i)
        grid.attach(Gtk.Label(label=actor, xalign=0), 0, 6 + i, 1, 1)
        grid.attach(role, 1, 6 + i, 1, 1)
        grid.attach(mode, 2, 6 + i, 1, 1)
        entries.append(role)
        modes.append(mode)
    lead = row(8, "Опережение, с", Gtk.SpinButton.new_with_range(0, 30, .1))
    lead.set_value(2)
    status = Gtk.Label(xalign=0, wrap=True, max_width_chars=58, selectable=True)
    layout.add(status)
    actions = Gtk.Box(spacing=8)
    layout.add(actions)
    cancel = Gtk.Button(label="Закрыть")
    submit = Gtk.Button(label="Создать проект")
    launch = Gtk.Button(label="Открыть в DAW Lab")
    launch.set_no_show_all(True)
    windows = Gtk.Button(label="С Windows VST")
    windows.set_tooltip_text("Открыть проект с сохранённым профилем Windows VST этой установки")
    windows.set_no_show_all(True)
    submit.get_style_context().add_class("suggested-action")
    actions.pack_start(launch, False, False, 0)
    actions.pack_start(windows, False, False, 0)
    actions.pack_end(submit, False, False, 0)
    actions.pack_end(cancel, False, False, 0)
    project = None
    busy = False

    def update(*_):
        if busy or project:
            return
        voices = kind.get_active() == 0
        loaded = voices and bool(sub.get_filename())
        detail.set_text("Ника и Ян · музыка и эффекты · общая реверберация" if voices else
                        "Только стереошина Master, без дорожек.")
        files.set_sensitive(voices)
        for widget in (clear, split, *modes, lead):
            widget.set_sensitive(loaded)
        for entry in entries:
            entry.set_sensitive(loaded and split.get_active())
        if loaded:
            status.set_text("Введите имена из файла. Остальные роли останутся в журнале." if split.get_active()
                            else "Все реплики попадут на обе голосовые дорожки.")
        else:
            status.set_text("Входы и выходы отключены. Дорожки не включены на запись.")
        submit.set_sensitive(bool(name.get_text().strip()) and bool(folder.get_filename()))

    def finish(result, error, preview):
        nonlocal busy, project
        busy = False
        cancel.set_sensitive(True)
        grid.set_sensitive(True)
        update()
        if error:
            status.set_text(message(error))
        elif preview:
            report = result[2]
            names = list(dict.fromkeys(r[2] for r in report["head"] if r[2]))
            split.set_active(len(names) == 2)
            if split.get_active():
                for entry, role in zip(entries, names):
                    entry.set_text(role)
            status.set_text(f"Реплик в файле — {report['total']}. " + (
                "Проверьте роли из первых строк." if split.get_active() else "Можно указать роли вручную."))
        else:
            project, report = result
            grid.set_sensitive(False)
            submit.hide()
            launch.show()
            if (BOX / "lib/ardour9/dawlab-remember-windows").is_file():
                windows.show()
            cancel.grab_focus()
            text = f"Создано · {project}"
            if report:
                text += f"\nРеплик — {report['total']}"
                if report["counts"]:
                    text += " · Ника %s · Ян %s" % tuple(report["counts"])
            status.set_text(text)

    def launched(error):
        nonlocal busy
        busy = False
        if error is None:
            win.destroy()
        else:
            actions.set_sensitive(True)
            status.set_text(f"Проект сохранён · {project}\n{error}")

    def open_session(button):
        nonlocal busy
        if not project or busy:
            return
        if button == launch:
            try:
                sp.Popen([BOX / "start.sh", project], cwd=BOX, start_new_session=True)
                win.destroy()
            except OSError as err:
                status.set_text(message(err))
            return
        busy = True
        actions.set_sensitive(False)
        status.set_text("Проверяем сохранённый профиль Windows VST…")

        def background():
            try:
                open_with_windows(project)
            except sp.TimeoutExpired:
                GLib.idle_add(launched, "Проверка заняла слишком долго. Проверьте, открылась ли DAW Lab.")
            except Exception as err:
                GLib.idle_add(launched, message(err))
            else:
                GLib.idle_add(launched, None)

        threading.Thread(target=background, daemon=True).start()

    def work(preview=False):
        nonlocal busy
        if busy or project:
            return
        empty = kind.get_active() == 1
        path = sub.get_filename() if not empty else None
        src = Path(path) if path else None
        roles = [e.get_text() for e in entries] if src and split.get_active() else None
        if not preview and not folder.get_filename():
            status.set_text("Выберите папку для проекта.")
            return
        args = (Path(folder.get_filename() or "."), name.get_text(), empty, src, roles,
                round(lead.get_value() * 1000), tuple(gen.MODES[m.get_active()] for m in modes))
        busy = True
        grid.set_sensitive(False)
        cancel.set_sensitive(False)
        submit.set_sensitive(False)
        status.set_text("Проверяем субтитры…" if preview else "Создаём проект…")

        def background():
            try:
                result = parse(src, None) if preview else create(*args)
            except Exception as err:
                GLib.idle_add(finish, None, err, preview)
            else:
                GLib.idle_add(finish, result, None, preview)

        threading.Thread(target=background, daemon=True).start()

    for widget, signal in ((kind, "changed"), (split, "toggled"), (name, "changed"), (folder, "selection-changed")):
        widget.connect(signal, update)
    clear.connect("clicked", lambda *_: (sub.unselect_all(), update()))
    sub.connect("file-set", lambda *_: work(True))
    cancel.connect("clicked", lambda *_: win.destroy())
    submit.connect("clicked", lambda *_: work())
    launch.connect("clicked", open_session)
    windows.connect("clicked", open_session)
    win.connect("delete-event", lambda *_: busy)
    win.connect("destroy", lambda *_: Gtk.main_level() and Gtk.main_quit())
    win.show_all()
    update()
    name.grab_focus()
    return win


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", action="store_true", help="создать проект без окна и запуска DAW")
    parser.add_argument("--folder", type=Path)
    parser.add_argument("--name")
    parser.add_argument("--empty", action="store_true")
    parser.add_argument("--subtitles", type=Path)
    parser.add_argument("--roles", nargs=2)
    parser.add_argument("--lead-ms", type=int, default=2000)
    parser.add_argument("--modes", nargs=2, choices=gen.MODES, default=("region", "placeholder"))
    args = parser.parse_args()
    if args.cli:
        if not args.name or not args.folder:
            parser.error("--cli требует --name и --folder")
        del args.cli
        try:
            path, report = create(**vars(args))
            print(path)
            if report:
                print(f"Реплик в проекте — {report['total']}")
        except (OSError, RuntimeError, ValueError, sp.SubprocessError, ET.ParseError) as err:
            sys.exit(message(err))
    elif len(sys.argv) > 1:
        parser.error("Для создания без окна укажите --cli")
    else:
        window()
        from gi.repository import Gtk
        Gtk.main()


if __name__ == "__main__":
    main()
