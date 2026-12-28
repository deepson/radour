// SPDX-License-Identifier: GPL-3.0-or-later
//! Global key editor. Scope and search follow gtk2_ardour/keyeditor.cc
//! at 22ed8656c2533e325322ff11831448e5123e0d4b. Persist stable action IDs,
//! never translated labels, GPUI event names or volatile menu row numbers.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Command = (usize, usize);
struct Entry(&'static str, Command);
const ENTRIES: &[Entry] = &[
    Entry("toggle", (1, 0)),
    Entry("start", (1, 1)),
    Entry("end", (1, 30)),
    Entry("previous_region", (1, 2)),
    Entry("next_region", (1, 3)),
    Entry("play_selection", (1, 13)),
    Entry("play_from", (1, 21)),
    Entry("preroll", (18, 0)),
    Entry("record", (18, 1)),
    Entry("record_lead", (18, 2)),
    Entry("count_in", (18, 3)),
    Entry("loop_record", (1, 27)),
    Entry("metronome", (1, 18)),
    Entry("auto_return", (1, 17)),
    Entry("auto_play", (1, 10)),
    Entry("auto_input", (1, 9)),
    Entry("loop", (1, 16)),
    Entry("punch", (1, 23)),
    Entry("punch_in", (1, 24)),
    Entry("punch_out", (1, 25)),
    Entry("panic", (1, 22)),
    Entry("reset_peaks", (1, 12)),
    Entry("unsolo", (1, 11)),
    Entry("previous_cue", (1, 28)),
    Entry("next_cue", (1, 29)),
    Entry("repeat_cue", (1, 4)),
    Entry("listen_cue", (19, 1)),
    Entry("context_cue", (19, 2)),
    Entry("select_cue", (19, 3)),
    Entry("select_role", (19, 4)),
    Entry("loop_cue", (19, 5)),
    Entry("punch_cue", (19, 6)),
    Entry("marker", (1, 5)),
    Entry("range", (1, 6)),
    Entry("previous_marker", (1, 7)),
    Entry("next_marker", (1, 8)),
    Entry("add_track", (3, 5)),
    Entry("find_track", (3, 11)),
    Entry("solo", (3, 13)),
    Entry("mute", (3, 14)),
    Entry("arm", (3, 12)),
    Entry("track_up", (3, 15)),
    Entry("track_down", (3, 16)),
    Entry("taller", (3, 0)),
    Entry("shorter", (3, 1)),
    Entry("height_reset", (3, 10)),
    Entry("split", (2, 15)),
    Entry("snap", (2, 18)),
    Entry("smart", (2, 19)),
    Entry("trim_start", (7, 48)),
    Entry("trim_end", (7, 49)),
    Entry("trim_previous", (7, 50)),
    Entry("trim_next", (7, 51)),
    Entry("fade_in", (7, 5)),
    Entry("crossfade_in", (7, 7)),
    Entry("crossfade_out", (7, 8)),
    Entry("gain_up", (7, 3)),
    Entry("gain_down", (7, 4)),
    Entry("normalize", (7, 20)),
    Entry("rename", (7, 18)),
    Entry("group", (7, 44)),
    Entry("ungroup", (7, 45)),
    Entry("reset_gain", (7, 46)),
    Entry("reset_envelope", (7, 47)),
    Entry("follow", (4, 0)),
    Entry("reduced", (4, 1)),
    Entry("cue_tools", (4, 12)),
    Entry("clip_tools", (4, 13)),
    Entry("logarithmic", (4, 30)),
    Entry("rms", (4, 31)),
    Entry("wave_in", (4, 32)),
    Entry("wave_out", (4, 33)),
    Entry("wave_reset", (4, 34)),
    Entry("locate", (4, 35)),
    Entry("summary", (4, 36)),
    Entry("vertical_summary", (4, 37)),
    Entry("audio_grid", (5, 9)),
    Entry("midi_grid", (5, 10)),
    Entry("recorder", (5, 6)),
    Entry("cues", (5, 7)),
    Entry("keys", (5, 11)),
    Entry("import", (0, 8)),
    Entry("save", (0, 0)),
    Entry("snapshot", (0, 6)),
    Entry("new", (0, 9)),
    Entry("open", (0, 10)),
    Entry("recent", (0, 11)),
    Entry("meterbridge", (5, 12)),
    Entry("spectrum", (5, 13)),
    Entry("big_clock", (5, 14)),
    Entry("transport_pad", (5, 15)),
    Entry("locations", (5, 16)),
    Entry("plugin_load", (5, 17)),
    Entry("keyboard", (5, 18)),
    Entry("midi_log", (5, 19)),
    Entry("monitor_cut", (0, 16)),
    Entry("monitor_dim", (0, 17)),
    Entry("monitor_mono", (0, 18)),
    Entry("session_properties", (0, 19)),
    Entry("review", (5, 21)),
];
const GROUPS: [&str; 6] = ["Все", "Транспорт", "Реплики", "Монтаж", "Вид", "Сессия"];
impl Entry {
    fn group(&self) -> usize {
        match self.1 {
            (19, _) | (1, 4 | 28 | 29) | (4, 12) | (5, 7) => 2,
            (1 | 18, _) => 1,
            (2 | 3 | 7, _) => 3,
            (4 | 5, _) => 4,
            _ => 5,
        }
    }
    fn local(&self) -> bool {
        matches!(self.1, (18, 1..=3) | (1, 27) | (3, 12))
    }
    fn title(&self) -> &'static str {
        crate::tr(Live::captions(self.1.0)[self.1.1].0)
    }
    fn standard(&self) -> u16 {
        let key = match self.1 {
            (7, 3) => "Alt+6",
            (7, 4) => "Alt+7",
            _ => Live::captions(self.1.0)[self.1.1].1,
        };
        parse(key).unwrap_or(NONE)
    }
}
const DEFAULT: u16 = 0;
const NONE: u16 = 1;
const CTRL: u16 = 256;
const ALT: u16 = 512;
const SHIFT: u16 = 1024;
const KEYS: &[&str] = &[
    "", "", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "left", "right",
    "up", "down", "home", "end", "space", "[", "]", "\u{60}", ",", ".", "pageup", "pagedown",
];
fn code(name: &str) -> Option<u16> {
    let s = name.to_lowercase();
    let mut name = match s.as_str() {
        "←" => "left",
        "→" => "right",
        "↑" => "up",
        "↓" => "down",
        "пробел" => "space",
        "bracketleft" | "х" => "[",
        "bracketright" | "ъ" => "]",
        "grave" | "ё" => "\u{60}",
        "comma" | "less" | "<" | "б" => ",",
        "period" | "greater" | ">" | "ю" => ".",
        key => key,
    };
    if name.chars().count() == 1
        && let Some(i) = "фисвуапршолдьтщзйкыегмцчня"
            .chars()
            .position(|v| name.starts_with(v))
    {
        name = KEYS[i + 2];
    }
    KEYS.iter()
        .position(|v| *v == name)
        .filter(|i| *i > 1)
        .map(|i| i as u16)
}
fn parse(s: &str) -> Option<u16> {
    if s.is_empty() {
        return Some(NONE);
    }
    let mut parts = s.rsplit('+');
    let mut value = code(parts.next()?)?;
    for p in parts {
        let flag = match p.to_ascii_lowercase().as_str() {
            "ctrl" => CTRL,
            "alt" => ALT,
            "shift" => SHIFT,
            _ => return None,
        };
        if value & flag != 0 {
            return None;
        }
        value |= flag;
    }
    Some(value)
}
fn event(k: &Keystroke) -> Option<u16> {
    let m = k.modifiers;
    Some(
        code(&k.key)?
            | if m.control || m.platform { CTRL } else { 0 }
            | if m.alt { ALT } else { 0 }
            | if m.shift || matches!(k.key.as_str(), "<" | ">" | "less" | "greater") {
                SHIFT
            } else {
                0
            },
    )
}
fn name(value: u16, ru: bool) -> String {
    let key = KEYS[(value & 255) as usize];
    let mut out = String::new();
    if value & CTRL != 0 {
        out.push_str("Ctrl+")
    }
    if value & ALT != 0 {
        out.push_str("Alt+")
    }
    if value & SHIFT != 0 {
        out.push_str("Shift+")
    }
    out.push_str(match (ru, key) {
        (true, "space") => crate::tr("Пробел"),
        (true, "up") => "↑",
        (true, "down") => "↓",
        (true, "left") => "←",
        (true, "right") => "→",
        (_, "home") => "Home",
        (_, "end") => "End",
        (_, "space") => "Space",
        (_, "left") => "Left",
        (_, "right") => "Right",
        (_, "up") => "Up",
        (_, "down") => "Down",
        _ => return out + &key.to_ascii_uppercase(),
    });
    out
}

fn permitted(value: u16) -> bool {
    if value == NONE {
        return true;
    }
    let base = KEYS[(value & 255) as usize];
    let mods = value & !255;
    ENTRIES.iter().any(|e| e.standard() == value)
        || (base.starts_with('f')
            && base.len() > 1
            && (mods == SHIFT || base == "f12" && mods == 0))
        || (mods == (CTRL | ALT)
            && base.len() == 1
            && base.as_bytes()[0].is_ascii_alphanumeric()
            && !matches!(base, "p" | "z" | "f" | "0"))
}
type Saved = BTreeMap<String, String>;
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Saved", into = "Saved")]
pub(super) struct Bindings([u16; ENTRIES.len()]);
impl Default for Bindings {
    fn default() -> Self {
        Self([DEFAULT; ENTRIES.len()])
    }
}
impl From<Bindings> for Saved {
    fn from(v: Bindings) -> Self {
        ENTRIES
            .iter()
            .zip(v.0)
            .filter(|(_, key)| *key != DEFAULT)
            .map(|(e, key)| (e.0.into(), name(key, false)))
            .collect()
    }
}
impl TryFrom<Saved> for Bindings {
    type Error = String;
    fn try_from(map: Saved) -> Result<Self, String> {
        let mut keys = Self::default();
        for (id, s) in map {
            let i = index(&id)?;
            let n = parse(&s)
                .filter(|k| permitted(*k))
                .ok_or(crate::tr("Недопустимая клавиша"))?;
            if n != ENTRIES[i].standard() {
                keys.0[i] = n
            }
        }
        // Validate the completed set. A key may have moved to another action.
        for (i, key) in keys.0.iter().enumerate() {
            keys.check(i, *key)?;
        }
        Ok(keys)
    }
}
fn index(id: &str) -> Result<usize, String> {
    ENTRIES
        .iter()
        .position(|e| e.0 == id)
        .ok_or(crate::tr("Нет такого действия").into())
}
impl Bindings {
    fn effective(&self, i: usize) -> u16 {
        if self.0[i] == DEFAULT {
            ENTRIES[i].standard()
        } else {
            self.0[i]
        }
    }
    fn check(&self, i: usize, value: u16) -> Result<(), String> {
        if value > NONE {
            if !permitted(value) {
                return Err(crate::tr(
                    "Зарезервировано. Попробуйте F12, Shift+F1…F12 или Ctrl+Alt+буква",
                )
                .into());
            }
            if let Some(j) = (0..ENTRIES.len()).find(|&j| j != i && self.effective(j) == value) {
                return Err(crate::i18n::message(
                    "{} уже назначено · {}",
                    &[
                        format_args!("{}", name(value, true)),
                        format_args!("{}", ENTRIES[j].title()),
                    ],
                ));
            }
        }
        Ok(())
    }
    fn set(&mut self, i: usize, value: u16) -> Result<(), String> {
        let std = ENTRIES[i].standard();
        let k = if value == DEFAULT { std } else { value };
        self.check(i, k)?;
        self.0[i] = if k == std { DEFAULT } else { k };
        Ok(())
    }
    pub(super) fn hint(&self, i: usize, j: usize, old: &'static str) -> SharedString {
        let pair = if (i, j) == (7, 0) { (2, 15) } else { (i, j) };
        if let Some(k) = ENTRIES.iter().position(|e| e.1 == pair)
            && self.0[k] != DEFAULT
        {
            name(self.0[k], crate::i18n::code() == "ru").into()
        } else {
            crate::tr(old).into()
        }
    }
    pub(super) fn tooltip(&self, id: &str, old: &'static str) -> SharedString {
        if self.0.iter().all(|k| *k == DEFAULT) {
            return crate::tr(old).into();
        }
        let (cmd, title, tail) = match id {
            "click" => ("metronome", crate::tr("Метроном"), ""),
            "home" => (
                "start",
                crate::tr("В начало сессии"),
                crate::tr("  ·  ПКМ к предыдущему региону"),
            ),
            "end" => (
                "end",
                crate::tr("В конец сессии"),
                crate::tr("  ·  ПКМ к следующему региону"),
            ),
            "loop" => (
                "loop",
                crate::tr("Петля"),
                crate::tr("  ·  Границы по выделению  ]"),
            ),
            "midi-panic" => ("panic", old, ""),
            "play-selection" => ("play_selection", crate::tr("Воспроизвести выделение"), ""),
            "play" => ("toggle", crate::tr("Воспроизведение"), ""),
            "stop" => ("toggle", crate::tr("Стоп"), ""),
            "auto" => (
                "auto_play",
                crate::tr("Автовоспроизведение после перехода"),
                "",
            ),
            "record" => (
                "record",
                crate::tr("Запись"),
                crate::tr("  ·  ПКМ для режима"),
            ),
            _ => return crate::tr(old).into(),
        };
        let Ok(i) = index(cmd) else {
            return crate::tr(old).into();
        };
        format!("{title}  {}{tail}", name(self.effective(i), true)).into()
    }
    fn lookup(&self, n: u16) -> Option<Option<Command>> {
        if let Some(i) = self.0.iter().position(|k| *k == n) {
            return Some(Some(ENTRIES[i].1));
        }
        self.0
            .iter()
            .enumerate()
            .any(|(i, k)| *k != DEFAULT && ENTRIES[i].standard() == n)
            .then_some(None)
    }
    pub(super) fn list(&self, revision: u64) -> Value {
        let rows: Vec<_> = ENTRIES
            .iter()
            .enumerate()
            .map(|(i, e)| {
                json!({
                   "id":e.0,"title":e.title(),"key":name(self.effective(i),false),
                   "default":name(e.standard(),false),"local":e.local()
                })
            })
            .collect();
        json!({"revision":revision,"bindings":rows})
    }
}
#[derive(Default)]
pub(super) struct Editor {
    group: usize,
    query: String,
    searching: bool,
    capture: Option<usize>,
    message: String,
    reset: bool,
}
impl Editor {
    fn accepts(&self, e: &Entry, binding: u16) -> bool {
        if self.group != 0 && e.group() != self.group {
            return false;
        }
        if self.query.is_empty() {
            return true;
        }
        let q = self.query.to_lowercase();
        e.0.contains(&q)
            || e.title().to_lowercase().contains(&q)
            || name(binding, true).to_lowercase().contains(&q)
            || name(binding, false).to_lowercase().contains(&q)
    }
    pub(super) fn status(&self) -> Value {
        json!({"query":self.query,"group":self.group,"listening":self.capture.map(|i|ENTRIES[i].0),
               "message":self.message,"reset":self.reset})
    }
}
impl Live {
    pub(super) fn bind_key(&mut self, a: &Value) -> Result<(), String> {
        let i = index(a["id"].as_str().ok_or(crate::tr("Действие"))?)?;
        if ENTRIES[i].local() {
            return Err(crate::tr("Назначения для записи изменяются только в окне клавиш").into());
        }
        let mut keys = self.views.current.bindings;
        let s = a["key"].as_str().ok_or(crate::tr("Клавиши"))?;
        keys.set(
            i,
            if s == "default" {
                DEFAULT
            } else {
                parse(s).ok_or(crate::tr("Неизвестное сочетание"))?
            },
        )?;
        self.change(|p| p.bindings = keys);
        Ok(())
    }
    pub(super) fn shortcut_override(
        &mut self,
        k: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let bindings = &self.views.current.bindings;
        if self.gesture.is_some()
            || self.floating.is_some()
            || self.menu.is_some()
            || self.inspector.is_some()
            || *bindings == Bindings::default()
        {
            return false;
        }
        let Some(key) = event(&k.keystroke) else {
            return false;
        };
        let Some(action) = bindings.lookup(key) else {
            return false;
        };
        if k.is_held {
            return true;
        }
        if let Some((i, j)) = action {
            self.run_shortcut(i, j, w, cx);
        }
        true
    }
    fn assign(&mut self, i: usize, n: u16) {
        let mut map = self.views.current.bindings;
        match map.set(i, n) {
            Ok(()) => {
                self.change(|p| p.bindings = map);
                self.key_editor.capture = None;
                self.key_editor.message = format!(
                    "{} · {}",
                    ENTRIES[i].title(),
                    if map.effective(i) == NONE {
                        crate::tr("сочетание снято").into()
                    } else {
                        name(map.effective(i), true)
                    }
                );
            }
            Err(msg) => self.key_editor.message = msg,
        }
    }
    pub(super) fn binding_key(&mut self, k: &Keystroke) -> bool {
        let b = &mut self.key_editor;
        let key = k.key.as_str();
        if key == "escape" && (b.capture.is_some() || b.searching || b.reset) {
            b.capture = None;
            b.searching = false;
            b.reset = false;
            b.message.clear();
            return true;
        }
        if let Some(i) = b.capture {
            if matches!(key, "backspace" | "delete") {
                self.assign(i, NONE)
            } else if let Some(v) = event(k) {
                self.assign(i, v)
            } else {
                b.message = crate::tr("Эта клавиша недоступна").into()
            }
            return true;
        }
        if k.modifiers.control && matches!(key, "f" | "а") {
            b.searching = true;
            b.query.clear();
            b.message.clear();
            b.reset = false;
            return true;
        }
        if b.searching {
            match key {
                "backspace" => {
                    b.query.pop();
                }
                "enter" | "return" => b.searching = false,
                _ if !k.modifiers.control && !k.modifiers.alt => {
                    let ch = if key == "space" {
                        " "
                    } else {
                        k.key_char.as_deref().unwrap_or(key)
                    };
                    if ch.chars().count() == 1 && b.query.len() < 96 {
                        b.query.push_str(ch)
                    }
                }
                _ => (),
            }
            return true;
        }
        false
    }

    pub(super) fn key_page(&self, cx: &Context<Self>, content: Stateful<Div>) -> Stateful<Div> {
        let b = &self.key_editor;
        let map = &self.views.current.bindings;
        let mut tabs = pack().h(px(26.)).flex_none();
        for (i, t) in GROUPS.iter().enumerate() {
            tabs = tabs.child(
                tool(
                    cx,
                    ("key-group", i),
                    crate::tr(t),
                    b.group == i,
                    move |v, _, _| {
                        v.key_editor = Editor {
                            group: i,
                            ..Default::default()
                        };
                    },
                )
                .min_w_0()
                .truncate(),
            );
        }
        let search = pack()
            .h(px(26.))
            .flex_none()
            .child(
                label(
                    if b.query.is_empty() {
                        if b.searching {
                            "│"
                        } else {
                            crate::tr("Найти действие или клавиши · Ctrl+F")
                        }
                        .to_owned()
                    } else {
                        format!("{}{}", b.query, if b.searching { "│" } else { "" })
                    },
                    if b.searching { INK } else { MUTED },
                )
                .bg(dialog_style::entry(BLACK))
                .flex_1()
                .min_w_0()
                .px_1()
                .truncate()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, _, _, cx| {
                        let b = &mut v.key_editor;
                        b.searching = true;
                        b.capture = None;
                        b.message.clear();
                        b.reset = false;
                        cx.notify()
                    }),
                ),
            )
            .child(
                tool(cx, "clear-key-search", "×", false, |v, _, _| {
                    v.key_editor = Editor {
                        group: v.key_editor.group,
                        ..Default::default()
                    };
                })
                .w(px(25.)),
            );
        let mut rows = stack()
            .id(("key-list", b.group))
            .bg(dialog_style::entry(0x19191b))
            .overflow_y_scroll()
            .flex_1();
        let mut visible = 0;
        for (i, e) in ENTRIES.iter().enumerate() {
            let key = map.effective(i);
            if !b.accepts(e, key) {
                continue;
            }
            let hot = b.capture == Some(i);
            let custom = map.0[i] != DEFAULT;
            let pick = move |v: &mut Live| {
                v.key_editor = Editor {
                    group: v.key_editor.group,
                    query: v.key_editor.query.clone(),
                    capture: Some(i),
                    ..Default::default()
                };
            };
            rows = rows.child(
                pack()
                    .h(px(27.))
                    .flex_none()
                    .px_1()
                    .bg(if hot {
                        dialog_style::selected(0x425878)
                    } else if visible % 2 == 0 {
                        dialog_style::panel(0x222325)
                    } else {
                        dialog_style::entry(0x1b1c1e)
                    })
                    .child(
                        label(e.title(), if custom { GREEN } else { INK })
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    pick(v);
                                    cx.notify()
                                }),
                            ),
                    )
                    .child(
                        tool(
                            cx,
                            ("key-bind", i),
                            if hot {
                                crate::tr("Нажмите…").into()
                            } else if key == NONE {
                                "—".to_owned()
                            } else {
                                name(key, true)
                            },
                            hot,
                            move |v, _, _| pick(v),
                        )
                        .w(px(134.))
                        .flex_none(),
                    )
                    .child(
                        tool(cx, ("key-clear", i), "×", false, move |v, _, _| {
                            v.assign(i, NONE)
                        })
                        .w(px(26.))
                        .flex_none(),
                    )
                    .child(
                        tool(cx, ("key-default", i), "↺", false, move |v, _, _| {
                            v.assign(i, DEFAULT)
                        })
                        .w(px(26.))
                        .flex_none(),
                    ),
            );
            visible += 1;
        }
        if visible == 0 {
            rows = rows.child(label(crate::tr("Ничего не найдено"), MUTED).p_2());
        }
        let message = if !b.message.is_empty() {
            b.message.as_str()
        } else if b.capture.is_some() {
            crate::tr("Нажмите сочетание · Esc для отмены · Delete для удаления")
        } else {
            crate::tr("Нажмите на действие   ·   ×  удалить сочетание   ·   ↺  исходное")
        };
        content
            .child(tabs)
            .child(search)
            .child(rows)
            .child(
                label(
                    message.to_string(),
                    if b.capture.is_some() { GOLD } else { INK },
                )
                .text_size(px(12.))
                .truncate()
                .flex_none(),
            )
            .child(
                pack()
                    .h(px(26.))
                    .flex_none()
                    .child(
                        label(
                            crate::i18n::message(
                                "{visible} из {}",
                                &[format_args!("{visible}"), format_args!("{}", ENTRIES.len())],
                            ),
                            MUTED,
                        )
                        .flex_1(),
                    )
                    .child(tool(
                        cx,
                        "reset-bindings",
                        if b.reset {
                            crate::tr("Подтвердить сброс")
                        } else {
                            crate::tr("Вернуть исходные сочетания")
                        },
                        b.reset,
                        |v, _, _| {
                            if v.key_editor.reset {
                                v.change(|p| p.bindings = Bindings::default());
                                v.key_editor = Editor::default();
                            } else {
                                v.key_editor = Editor {
                                    reset: true,
                                    ..Default::default()
                                }
                            }
                        },
                    )),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::{Bindings, DEFAULT, ENTRIES, HashSet, Live, NONE, index, json, name, parse};
    #[test]
    fn stable_defaults_are_unique_and_accepted() {
        let mut ids = HashSet::new();
        let mut cmds = HashSet::new();
        let mut values = HashSet::new();
        for e in ENTRIES {
            assert!(ids.insert(e.0) && cmds.insert(e.1));
            let (i, j) = e.1;
            let raw = Live::captions(i)[j].1;
            let key = e.standard();
            assert!(raw.is_empty() || key > NONE, "{}", e.0);
            assert!(key == NONE || values.insert(key), "{} {raw}", e.0);
            assert_eq!(parse(&name(key, false)), Some(key));
            assert_eq!(parse(&name(key, true)), Some(key));
        }
        for (a, b) in [
            ("Ctrl+ь", "ctrl+m"),
            ("Alt+К", "alt+r"),
            ("Shift+<", "Shift+,"),
            ("Alt+←", "alt+left"),
        ] {
            assert_eq!(parse(a), parse(b));
        }
    }
    #[test]
    fn overrides_move_and_round_trip_by_action_name() {
        let mut map = Bindings::default();
        let i = index("next_cue").unwrap();
        let j = index("toggle").unwrap();
        let f12 = parse("F12").unwrap();
        let old = map.effective(i);
        assert!(map.set(j, old).is_err());
        assert!(map.set(i, parse("Ctrl+Space").unwrap()).is_err());
        assert!(map.set(i, parse("Ctrl+Alt+P").unwrap()).is_err());
        map.set(i, f12).unwrap();
        assert_eq!(map.lookup(old), Some(None));
        map.set(j, old).unwrap();
        assert_eq!(map.lookup(old), Some(Some((1, 0))));
        assert_eq!(map.lookup(f12), Some(Some((1, 29))));
        let state = serde_json::to_value(map).unwrap();
        assert_eq!(state, json!({"next_cue":"F12","toggle":"Alt+Right"}));
        assert_eq!(serde_json::from_value::<Bindings>(state).unwrap(), map);
        assert!(map.set(i, DEFAULT).is_err());
        map.set(j, NONE).unwrap();
        map.set(i, DEFAULT).unwrap();
        assert_eq!(map.lookup(old), None);
        for bad in [
            json!({"next_cue":"Alt+Left"}),
            json!({"new":"Esc"}),
            json!({"open":"Ctrl+Ctrl+M"}),
            json!({"bogus":"F12"}),
        ] {
            assert!(serde_json::from_value::<Bindings>(bad).is_err());
        }
    }
}
