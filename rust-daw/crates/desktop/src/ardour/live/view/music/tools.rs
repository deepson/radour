// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted portions from Ardour MidiView and the MIDI inspector
// Copyright (C) 2006-2016 David Robillard <d@drobilla.net>
// Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
// Copyright (C) 2007-2018 Paul Davis <paul@linuxaudiosystems.com>
// Copyright (C) 2008-2012 Hans Baier <hansfbaier@googlemail.com>
// Copyright (C) 2013-2017 John Emmas <john@creativepost.co.uk>
// Copyright (C) 2014-2017 Nick Mainsbridge <mainsbridge@gmail.com>
// Copyright (C) 2014-2018 Ben Loftis <ben@harrisonconsoles.com>
// Copyright (C) 2014-2019 Robin Gareus <robin@gareus.org>
// Copyright (C) 2015-2016 Tim Mayberry <mojofunk@gmail.com>
// Copyright (C) 2015-2017 André Nusser <andre.nusser@googlemail.com>
// Copyright (C) 2026 Paul Davis <paul@linuxaudiosystems.com>
//! ROLL-05/06/07/08. UI organization follows gtk2_ardour/midi_inspector.cc.
//! Chord spellings are adapted from Ardour share/chords.txt and chord
//! inversion/drop rules from MidiView, GPL-2.0-or-later.
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/midi_view.cc#L1088
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/share/chords.txt
use super::*;
use std::collections::BTreeSet;

const SHAPES: &[(&str, &[i64])] = &[
    ("maj", &[0, 4, 7]),
    ("min", &[0, 3, 7]),
    ("sus4", &[0, 5, 7]),
    ("sus2", &[0, 2, 7]),
    ("dim", &[0, 3, 6]),
    ("aug", &[0, 4, 8]),
    ("maj7", &[0, 4, 7, 11]),
    ("7", &[0, 4, 7, 10]),
    ("min7", &[0, 3, 7, 10]),
    ("min6", &[0, 3, 7, 9]),
    ("min7b5", &[0, 3, 6, 10]),
    ("dim7", &[0, 3, 6, 9]),
    ("sus2/7", &[0, 2, 7, 11]),
    ("sus4/7", &[0, 5, 7, 11]),
    ("maj7♯5", &[0, 4, 8, 11]),
    ("add9", &[0, 4, 7, 14]),
    ("min/9", &[0, 3, 7, 14]),
    ("maj6", &[0, 4, 7, 9]),
    ("dom9", &[0, 4, 7, 10, 14]),
    ("9", &[0, 4, 7, 11, 14]),
    ("min9", &[0, 3, 7, 10, 14]),
    ("maj6/9", &[0, 4, 7, 9, 14]),
];
const GRIDS: [(&str, i64); 16] = [
    ("Сетка", 0),
    ("1/4", 1),
    ("1/8", 2),
    ("1/16", 4),
    ("1/32", 8),
    ("1/64", 16),
    ("1/128", 32),
    ("1/8 T", 3),
    ("1/16 T", 6),
    ("1/32 T", 12),
    ("1/5", 5),
    ("1/10", 10),
    ("1/20", 20),
    ("1/7", 7),
    ("1/14", 14),
    ("1/28", 28),
];
fn ticks(which: usize, step: i64) -> i64 {
    let div = GRIDS[which].1;
    if div == 0 {
        step
    } else {
        (1920 + div / 2) / div
    }
}
#[derive(serde::Serialize)]
pub(super) struct Tools {
    pub(super) open: bool,
    groups: [bool; 3],
    enabled: [bool; 2],
    grid: [usize; 2],
    threshold: i64,
    strength: i64,
    swing: bool,
    amount: i64,
}
impl Default for Tools {
    fn default() -> Self {
        Self {
            open: false,
            groups: [false, true, false],
            enabled: [true, false],
            grid: [0; 2],
            threshold: 0,
            strength: 100,
            swing: false,
            amount: 100,
        }
    }
}
impl Tools {
    fn adjust(&mut self, which: usize, dir: i64, fine: bool) {
        match which {
            0 | 1 => {
                self.grid[which] =
                    (self.grid[which] as i64 + dir).rem_euclid(GRIDS.len() as i64) as usize
            }
            2 => {
                self.threshold =
                    (self.threshold + dir * if fine { 1 } else { 10 }).clamp(-1920, 1920)
            }
            3 => self.strength = (self.strength + dir * if fine { 1 } else { 5 }).clamp(0, 100),
            _ => self.amount = (self.amount + dir * if fine { 1 } else { 10 }).clamp(-250, 250),
        }
    }
}
pub(super) struct Pending {
    clip: String,
    rev: u64,
    remaining: BTreeSet<MusicNote>,
    count: usize,
}
impl Roll {
    pub(crate) fn piano_select(&mut self, a: &Value, s: &State, busy: bool) -> Result<(), String> {
        if !self.enabled || busy {
            return Err("Откройте F8 и завершите жест".into());
        }
        let c = self
            .clip(s)
            .filter(|c| a["clip"] == c.id)
            .ok_or("Выберите активный регион F8")?;
        let notes: Vec<MusicNote> =
            serde_json::from_value(a["notes"].clone()).map_err(|_| "Неверные MIDI-данные")?;
        let available: BTreeSet<_> = c.notes.iter().copied().collect();
        if notes.iter().any(|n| !available.contains(n)) {
            return Err("Выделение устарело".into());
        }
        if notes.iter().any(|n| n[4] != self.channel) {
            self.channels.solo = false;
        }
        self.list = None;
        self.tools.open = a["tools"] == true;
        self.set_notes(&notes);
        Ok(())
    }
    pub(super) fn expect_notes(&mut self, c: &Clip, rev: u64, removed: &[MusicNote], count: usize) {
        let old: BTreeSet<_> = removed.iter().copied().collect();
        self.pending = Some(Pending {
            clip: c.id.clone(),
            rev,
            count,
            remaining: c
                .notes
                .iter()
                .copied()
                .filter(|n| !old.contains(n))
                .collect(),
        });
    }
    pub(crate) fn after_notes(&mut self, s: &State) {
        self.after_crop(s);
        if let Some(p) = self.pending.as_ref()
            && s.snap.version.revision != p.rev
        {
            if let Some(c) = self.clip(s)
                && c.id == p.clip
                && s.snap.version.revision == p.rev + 1
            {
                let fresh: Vec<_> = c
                    .notes
                    .iter()
                    .copied()
                    .filter(|n| !p.remaining.contains(n))
                    .collect();
                if fresh.len() == p.count {
                    self.set_notes(&fresh)
                }
            }
            self.pending = None;
        }
    }
    pub(crate) fn clear_pending(&mut self) {
        self.cancel_crop();
        self.pending = None
    }
}

fn chord(input: &[MusicNote], op: usize) -> Result<Vec<MusicNote>, &'static str> {
    if input.is_empty() || input.len() > 16 {
        return Err("Выберите ноту или аккорд до 16 голосов");
    }
    let mut notes = input.to_vec();
    notes.sort_unstable_by_key(|r| r[1]);
    let root = notes[0];
    if input
        .iter()
        .any(|r| r[4] != root[4] || r[0].abs_diff(root[0]) > 15)
        || notes.windows(2).any(|p| p[0][1] == p[1][1])
    {
        return Err("Нужны разные высоты одного канала с разбросом до 15 тиков");
    }
    let top = notes.len() - 1;
    if let Some((_, intervals)) = SHAPES.get(op) {
        notes = intervals
            .iter()
            .map(|gap| {
                let mut r = root;
                r[1] += gap;
                if let Some(prev) = input.iter().find(|old| old[1] == r[1]) {
                    r[5] = prev[5]
                }
                r
            })
            .collect()
    } else {
        if top < 1 {
            return Err("Для обращения выберите аккорд");
        }
        let shift = (1 + (notes[top][1] - root[1]) / 12) * 12;
        match op - SHAPES.len() {
            0 => notes[0][1] += shift,
            1 => notes[top][1] -= shift,
            2 => notes[top - 1][1] -= 12,
            3 if top >= 2 => notes[top - 2][1] -= 12,
            4 if top >= 3 => {
                notes[top - 1][1] -= 12;
                notes[top - 3][1] -= 12;
            }
            _ => return Err("Недостаточно голосов для Drop"),
        }
    }
    if notes.iter().any(|r| !(0..=127).contains(&r[1])) {
        return Err("Аккорд выходит за диапазон MIDI");
    }
    Ok(notes)
}
impl Live {
    pub(super) fn quantize(&mut self) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let before = self.roll.picked(c);
        if !self.note_editable(c) || before.is_empty() || before.len() > 1024 {
            self.status =
                "Для квантизации выделите до 1024 нот при остановленном транспорте".into();
            return;
        }
        let opts = &self.roll.tools;
        if !opts.enabled[0] && !opts.enabled[1] {
            self.status = "Включите привязку начала или конца".into();
            return;
        }
        let mut args = json!({"op":"music.quantize","clip":c.id,"before":before,
            "start":opts.enabled[0],"end":opts.enabled[1],"start_grid":ticks(opts.grid[0],self.roll.step),
            "end_grid":ticks(opts.grid[1],self.roll.step),"strength":opts.strength,
            "swing":if opts.swing{opts.amount}else{0},"threshold":opts.threshold});
        if let Some(zone) = self.roll.channels.zone {
            args["op"] = json!("music.mpe_quantize");
            args["zone"] = json!(zone);
        }
        self.roll
            .expect_notes(c, s.snap.version.revision, &before, before.len());
        self.send(Action::Music(args));
    }
    fn chord_action(&mut self, action: usize) {
        let Some(c) = self.state.as_deref().and_then(|s| self.roll.clip(s)) else {
            return;
        };
        let from = self.roll.picked(c);
        let mut src = from.clone();
        src.sort_unstable_by_key(|r| r[1]);
        match chord(&src, action) {
            Ok(dest) => self.commit_notes(
                c.id.clone(),
                &src,
                &dest,
                if action < SHAPES.len() {
                    "voicing"
                } else {
                    "change"
                },
            ),
            Err(msg) => self.status = msg.into(),
        }
    }
    fn rhythm_setting(&self, cx: &Context<Self>, i: usize, title: &str, text: String) -> Div {
        let opt = &self.roll.tools;
        let check = match i {
            0 | 1 => Some(opt.enabled[i]),
            4 => Some(opt.swing),
            _ => None,
        };
        let prefix = match check {
            Some(true) => "✓ ",
            Some(false) => "□ ",
            _ => "",
        };
        let mut line = row().gap_0().h(px(26.)).flex_none().on_scroll(cx.listener(
            move |v, e: &ScrollEvent, _, cx| {
                let y = f32::from(e.delta.pixel_delta(px(28.)).y);
                if y == 0. {
                    return;
                }
                v.roll
                    .tools
                    .adjust(i, if y > 0. { 1 } else { -1 }, e.modifiers.shift);
                cx.stop_propagation();
                cx.notify();
            },
        ));
        if let Some(flag) = check {
            line = line.child(
                btn(
                    cx,
                    ("q-check", i),
                    format!("{prefix}{title}"),
                    flag,
                    move |v, _, _| {
                        if i < 2 {
                            v.roll.tools.enabled[i] = !flag
                        } else {
                            v.roll.tools.swing = !flag
                        }
                    },
                )
                .h(px(24.))
                .w(px(76.))
                .px_0()
                .text_size(px(11.)),
            )
        } else {
            line = line.child(
                label(format!("  {title}"), INK)
                    .w(px(76.))
                    .text_size(px(11.)),
            )
        }
        let arrow = |delta: i64, glyph: &'static str| {
            btn(
                cx,
                ("q-step", 2 * i + usize::from(delta > 0)),
                glyph,
                false,
                move |v, w, _| v.roll.tools.adjust(i, delta, w.modifiers().shift),
            )
            .h(px(24.))
            .w(px(20.))
            .px_0()
        };
        line.child(arrow(-1, "−"))
            .child(
                btn(cx, ("q-reset", i), text, false, move |v, _, _| {
                    let t = &mut v.roll.tools;
                    match i {
                        0 | 1 => t.adjust(i, 1, false),
                        2 => t.threshold = 0,
                        3 => t.strength = 100,
                        _ => t.amount = 100,
                    }
                })
                .w(px(61.))
                .h(px(24.))
                .px_0()
                .text_size(px(11.))
                .bg(rgb(0x171819))
                .text_color(rgb(CYAN)),
            )
            .child(arrow(1, "+"))
    }
    pub(super) fn note_tools(&self, cx: &Context<Self>, c: &Clip, linked: usize) -> Div {
        let t = &self.roll.tools;
        let header = |i: usize, title: &'static str| {
            btn(
                cx,
                ("note-tools-section", i),
                format!("{}  {title}", if t.groups[i] { "▾" } else { "▸" }),
                false,
                move |v, _, _| v.roll.tools.groups[i] = !v.roll.tools.groups[i],
            )
            .w_full()
            .h(px(25.))
            .justify_start()
            .text_size(px(12.))
        };
        let mut items = stack()
            .gap_0()
            .px(px(6.))
            .py(px(6.))
            .child(header(0, "Аккорды"));
        if t.groups[0] {
            let notes = self.roll.picked(c);
            let mut pitches: Vec<_> = notes.iter().map(|n| n[1]).collect();
            pitches.sort_unstable();
            let shape = pitches.first().map_or_else(Vec::new, |first| {
                pitches.iter().map(|p| p - first).collect::<Vec<_>>()
            });
            let voice = |i: usize, text: &'static str, wide: bool| {
                let on = SHAPES.get(i).is_some_and(|s| s.1 == shape.as_slice());
                btn(cx, ("chord", i), text, on, move |v, _, _| v.chord_action(i))
                    .w(px(if wide { 179. } else { 89. }))
                    .px_0()
                    .h(px(22.))
                    .text_size(px(11.))
            };
            for i in (0..SHAPES.len()).step_by(2) {
                if let Some(category) = match i {
                    0 => Some("Трезвучия"),
                    6 => Some("Четыре голоса"),
                    18 => Some("Расширенные"),
                    _ => None,
                } {
                    items = items.child(label(category, MUTED).h(px(19.)).text_size(px(11.)))
                }
                items = items.child(
                    row()
                        .gap_0()
                        .flex_none()
                        .child(voice(i, SHAPES[i].0, false))
                        .child(voice(i + 1, SHAPES[i + 1].0, false)),
                );
            }
            let count = SHAPES.len();
            items = items
                .child(
                    label("Обращения и Drop", MUTED)
                        .h(px(19.))
                        .text_size(px(11.)),
                )
                .child(
                    row()
                        .gap_0()
                        .flex_none()
                        .child(voice(count, "Вверх", false))
                        .child(voice(count + 1, "Вниз", false)),
                )
                .child(
                    row()
                        .gap_0()
                        .flex_none()
                        .child(voice(count + 2, "Drop 2", false))
                        .child(voice(count + 3, "Drop 3", false)),
                )
                .child(voice(count + 4, "Drop 2 + 4", true));
        }
        items = items.child(header(1, "Квантизация"));
        if t.groups[1] {
            items = items
                .child(self.rhythm_setting(cx, 0, "Начало", GRIDS[t.grid[0]].0.into()))
                .child(self.rhythm_setting(cx, 1, "Конец", GRIDS[t.grid[1]].0.into()))
                .child(self.rhythm_setting(cx, 2, "Порог", format!("{}", t.threshold)))
                .child(self.rhythm_setting(cx, 3, "Сила", format!("{}%", t.strength)))
                .child(self.rhythm_setting(cx, 4, "Свинг", format!("{}", t.amount)))
                .child(
                    btn(
                        cx,
                        "note-quantize",
                        "К сетке   Q",
                        false,
                        |v, _, _| v.quantize(),
                    )
                    .h(px(25.))
                    .w_full(),
                )
                .child(
                    label("Shift + колесо · по 1", MUTED)
                        .text_size(px(11.))
                        .h(px(20.)),
                );
        }
        items = items.child(header(2, "Регион"));
        if t.groups[2] {
            let start = c.start;
            for (name, value) in [
                ("Название", c.region_name.clone()),
                ("Дорожка", c.name.clone()),
                ("Начало", c.start.to_string()),
                ("Длина", c.length.to_string()),
                ("В файле", c.offset.to_string()),
                ("Ноты", c.notes.len().to_string()),
                ("Связано", linked.to_string()),
            ] {
                items = items.child(
                    row()
                        .h(px(22.))
                        .flex_none()
                        .child(label(name, MUTED).w(px(68.)))
                        .child(label(value, CYAN).truncate().flex_1()),
                );
            }
            items = items.child(
                btn(
                    cx,
                    "piano-home",
                    "К началу региона",
                    false,
                    move |v, _, _| v.send(Action::Locate(start)),
                )
                .w_full(),
            )
        }
        div().w(px(SIDE_BAR)).flex_none().bg(rgb(0x303031)).child(
            div()
                .id("midi-tools")
                .size_full()
                .overflow_y_scroll()
                .child(items),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{SHAPES, Tools, chord, ticks};
    #[test]
    fn spellings_and_inversion_preserve_the_performance() {
        let src = [[111, 60, 480, 88, 7, 30]];
        let triad = chord(&src, 0).unwrap();
        assert_eq!(
            triad,
            [
                [111, 60, 480, 88, 7, 30],
                [111, 64, 480, 88, 7, 30],
                [111, 67, 480, 88, 7, 30]
            ]
        );
        let mut inv = chord(&triad, SHAPES.len()).unwrap();
        assert_eq!(inv[0][1], 72);
        inv = chord(&inv, SHAPES.len() + 1).unwrap();
        inv.sort();
        assert_eq!(inv, triad);
        assert!(chord(&triad, SHAPES.len() + 4).is_err());
        assert_eq!(chord(&triad, SHAPES.len() + 2).unwrap()[1][1], 52);
        assert!(chord(&[[111, 125, 480, 88, 7, 30]], 0).is_err());
    }
    #[test]
    fn registry_divisors_and_fine_controls() {
        assert_eq!(
            [ticks(0, 240), ticks(7, 480), ticks(13, 480), ticks(15, 480)],
            [240, 640, 274, 69]
        );
        let mut t = Tools::default();
        t.adjust(2, 1, false);
        t.adjust(3, -1, true);
        t.adjust(4, -1, true);
        assert_eq!((t.threshold, t.strength, t.amount), (10, 99, 99));
    }
}
