// SPDX-License-Identifier: GPL-3.0-or-later
//! Native linked MIDI sources. Only this view's focus, grid and selection are local.
use super::*;
pub(super) mod note_edit;
use daw_control::engine::{Clip, MusicNote};
mod channels;
mod lanes;
mod note_list;
mod note_mode;
mod selection;
mod sequence;
mod source;
mod step_entry;
mod tools;
mod tuning;
use note_edit::GridPos;
use serde_json::{Value, json};

const PADS: [(i64, &str); 8] = [
    (36, "Kick"),
    (38, "Snare"),
    (42, "Closed"),
    (46, "Open"),
    (41, "Low"),
    (43, "Mid"),
    (45, "Clap"),
    (49, "Crash"),
];
const NAME: [&str; 12] = [
    "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
];
const GOLD: u32 = 0xf0c782;
const CYAN: u32 = 0x8dd3df;
const VELOCITY_SCALE: f32 = 0.49;
const SIDE_BAR: f32 = 193.;
const KEY: f32 = 78.;

pub(super) struct Roll {
    tools: tools::Tools,
    history: Option<selection::History>,
    entry: Option<step_entry::Entry>,
    seq: sequence::Sequence,
    tuning: Option<tuning::Editor>,
    source: Option<source::Editor>,
    fit_notes: bool,
    piano_preview: bool,
    pub(super) enabled: bool,
    clip: usize,
    page: i64,
    bottom: i64,
    step: i64,
    keys: std::collections::BTreeSet<MusicNote>,
    selection: Option<MusicNote>,
    lanes: lanes::Lanes,
    channels: channels::Channels,
    list: Option<note_list::Draft>,
    velocity: i64,
    channel: i64,
}
impl Default for Roll {
    fn default() -> Self {
        Self {
            tools: Default::default(),
            history: None,
            entry: None,
            seq: Default::default(),
            tuning: None,
            source: None,
            fit_notes: false,
            piano_preview: false,
            enabled: true,
            clip: 0,
            page: 0,
            bottom: 48,
            step: 480,
            keys: Default::default(),
            selection: None,
            lanes: lanes::Lanes::default(),
            channels: channels::Channels::default(),
            list: None,
            velocity: 96,
            channel: 0,
        }
    }
}
fn name(key: i64) -> String {
    format!("{}{}", NAME[(key % 12) as usize], key / 12 - 1)
}
fn drums(clip: &Clip) -> bool {
    clip.octet
}
// Pages are sixteen cells wide. A different subdivision must not move the
// user away from a visible selection or jump back to the start of the clip.
fn grid_page(base: i64, old_step: i64, next_step: i64, focus: Option<i64>) -> i64 {
    let tick = focus
        .filter(|t| (base..base + old_step * 16).contains(t))
        .unwrap_or(base);
    tick / (next_step * 16)
}
impl Roll {
    fn clip<'a>(&self, s: &'a State) -> Option<&'a Clip> {
        s.music
            .clips
            .get(self.clip)
            .or_else(|| s.music.clips.first())
    }
    fn visible(&self, c: &Clip) -> Option<MusicNote> {
        c.notes.iter().copied().find(|&n| Some(n) == self.selection)
    }
    pub(super) fn choose(&mut self, i: usize, c: &Clip) {
        self.history = None;
        self.lanes.editor = None;
        self.channels = channels::Channels::default();
        self.list = None;
        self.source = None;
        self.clip = i;
        self.set_notes(&[]);
        self.page = 0;
        self.channel = c
            .notes
            .first()
            .map_or(if drums(c) { 9 } else { 0 }, |n| n[4]);
        self.bottom = (c.notes.iter().map(|n| n[1]).min().unwrap_or(48) / 12 * 12).clamp(0, 103);
    }
}

impl Live {
    fn step_note(&mut self, key: i64, tick: i64) {
        let Some(c) = self.state.as_deref().and_then(|s| self.roll.clip(s)) else {
            return;
        };
        if tick < 0 || tick >= c.length {
            return;
        }
        let hit = c
            .notes
            .iter()
            .copied()
            .filter(|n| self.roll.shown(n) && n[1] == key && n[0] <= tick && tick < n[0] + n[2])
            .max_by_key(|n| n[4] == self.roll.channel);
        if let Some(n) = hit {
            if Some(n) == self.roll.selection {
                if self.roll.picked(c).is_empty() {
                    self.status = note_edit::AMBIGUOUS.into();
                    return;
                }
                self.commit_notes(c.id.clone(), &[n], &[], "remove");
            } else {
                self.roll.set_notes(&[n]);
            }
        } else if self.note_editable(c) {
            let at = tick / self.roll.step * self.roll.step;
            let duration = (self.roll.step * 4 / 5).min(c.length - at);
            let channel = if drums(c) { 9 } else { self.roll.channel };
            let note = [at, key, duration, self.roll.velocity, channel, 64];
            self.commit_notes(c.id.clone(), &[], &[note], "insert");
        }
    }
    pub(super) fn music_bar(&self, cx: &Context<Self>, s: &State) -> Div {
        let m = &s.music;
        let show = self.roll.enabled && !m.clips.is_empty();
        let mut bar = row()
            .h(px(38.))
            .bg(rgb(0x303235))
            .px_2()
            .child(btn(
                cx,
                "arrange",
                crate::tr("Дорожки"),
                !show,
                |v, _, _| v.show(Page::Editor),
            ))
            .when(!m.clips.is_empty(), |r| {
                r.child(btn(cx, "roll", "Piano roll", show, |v, _, _| {
                    v.show(Page::Piano)
                }))
            })
            .child(div().w(px(6.)))
            .child(
                label(
                    format!(
                        "{:.1} BPM",
                        s.snap
                            .session
                            .transport
                            .analysis
                            .as_ref()
                            .map_or(m.bpm, |a| a.bpm)
                    ),
                    GREEN,
                )
                .font_weight(FontWeight::BOLD),
            );
        if m.simple {
            for d in [-1, 1] {
                let bpm = (m.bpm.round() as i64 + d).clamp(30, 300);
                bar = bar.child(btn(
                    cx,
                    if d < 0 { "slower" } else { "faster" },
                    if d < 0 { "−" } else { "+" },
                    false,
                    move |v, _, _| v.send(Action::Music(json!({"op":"music.tempo","bpm":bpm}))),
                ));
            }
        }
        let beats = m.meter[0] % 7 + 1;
        bar = bar
            .child(btn(
                cx,
                "meter",
                format!("{} / {}", m.meter[0], m.meter[1]),
                false,
                move |v, _, _| v.send(Action::Music(json!({"op":"music.meter","beats":beats}))),
            ))
            .child(div().w(px(12.)));
        let analysis = s.snap.session.transport.analysis.as_ref();
        let clock = analysis.is_some_and(|a| a.clock);
        bar = bar.child(btn(cx, "clock", "MIDI Clock", clock, move |v, _, _| {
            v.send(Action::Music(json!({"op":"music.clock","enabled":!clock})))
        }));
        if !m.scenes.is_empty() {
            bar = bar.child(label(crate::tr("Сцены"), MUTED));
            for &i in m.scenes.iter().take(6) {
                bar = bar.child(btn(
                    cx,
                    ("scene", i as usize),
                    format!("▶  {}", i + 1),
                    analysis.is_some_and(|a| a.row == i),
                    move |v, _, _| v.send(Action::Scene(i)),
                ));
            }
            bar = bar.child(btn(
                cx,
                "scenes-stop",
                crate::tr("■  Сцены"),
                false,
                |v, _, _| v.send(Action::Scene(-1)),
            ));
        }
        bar.child(div().flex_1())
            .child(label(format!("{} PPQN", m.ppqn), MUTED))
            .child(btn(
                cx,
                "music-undo",
                crate::tr("↶  Отменить"),
                false,
                |v, _, _| v.send(Action::Undo),
            ))
            .child(btn(
                cx,
                "music-redo",
                crate::tr("↷  Вернуть"),
                false,
                |v, _, _| v.send(Action::Redo),
            ))
    }

    fn instruments(&self, cx: &Context<Self>, s: &State, c: &Clip) -> Div {
        let mut col = div()
            .flex()
            .flex_col()
            .w(px(SIDE_BAR))
            .flex_none()
            .bg(rgb(0x25272a))
            .child(
                label(crate::tr("ИНСТРУМЕНТЫ"), MUTED)
                    .px_3()
                    .py_2()
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD),
            );
        let mut seen = HashSet::new();
        for (i, t) in s.music.clips.iter().enumerate() {
            if !seen.insert(&t.track) {
                continue;
            }
            let on = t.track == c.track;
            col = col.child(
                btn(
                    cx,
                    ("inst", i),
                    crate::i18n::message(
                        "{}     {} вых.",
                        &[format_args!("{}", t.name), format_args!("{}", t.outputs)],
                    ),
                    on,
                    move |v, _, _| {
                        if let Some(c) = v.state.as_ref().and_then(|s| s.music.clips.get(i)) {
                            v.roll.choose(i, c);
                        }
                    },
                )
                .h(px(34.))
                .justify_start()
                .truncate()
                .rounded_none(),
            );
        }
        let analysis = s.snap.session.transport.analysis.as_ref();
        if let Some(a) = analysis
            && !a.pads.is_empty()
        {
            let mut display = row()
                .items_end()
                .px_2()
                .py_1()
                .gap_1()
                .h(px(42.))
                .bg(rgb(0x14191c));
            for &height in &a.pads {
                display = display.child(
                    div()
                        .flex_1()
                        .h(px(f32::from(height.max(1))))
                        .bg(rgb(if height > 0 { 0x74ddaa } else { 0x52646c })),
                );
            }
            col = col.child(display);
        }
        if !s.music.buses.is_empty() {
            col = col.child(
                label(crate::tr("ШИНЫ   /   дБ"), MUTED)
                    .px_3()
                    .py_2()
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD),
            );
        }
        for (i, b) in s.music.buses.iter().enumerate() {
            let db = 20. * b.gain.log10();
            let id = b.id.clone();
            let mut r = row()
                .px_1()
                .h(px(37.))
                .child(label(b.name.clone(), INK).truncate().flex_1().min_w_0());
            for d in [-1, 0, 1] {
                let gain = if d == 0 {
                    if b.gain > 0. { 0. } else { 1. }
                } else {
                    10_f64.powf(((db.max(-60.) + d as f64).clamp(-60., 6.)) / 20.)
                };
                let a = json!({"op":"music.bus","bus":id,"gain":gain});
                let text = match d {
                    -1 => "−".into(),
                    1 => "+".into(),
                    _ if b.gain == 0. => "−∞".into(),
                    _ => format!("{db:+.1}"),
                };
                r = r.child(
                    btn(
                        cx,
                        ("stem", i * 3 + (d + 1) as usize),
                        text,
                        false,
                        move |v, _, _| v.send(Action::Music(a.clone())),
                    )
                    .w(px(if d == 0 { 43. } else { 24. }))
                    .px_0()
                    .bg(rgb(if d == 0 { 0x15181b } else { BAR }))
                    .text_color(rgb(if b.gain == 0. { GOLD } else { INK })),
                );
            }
            col = col.child(r);
        }
        if let Some(a) = analysis {
            let mut display = div()
                .flex()
                .items_end()
                .gap(px(1.))
                .h(px(66.))
                .px_2()
                .bg(rgb(0x13181b));
            for &db in &a.spectrum {
                display = display.child(
                    div()
                        .flex_1()
                        .h(px((f32::from(db) * 0.88).max(1.)))
                        .bg(rgb(if db > 65 { GOLD } else { CYAN })),
                );
            }
            col = col
                .child(
                    label(crate::tr("RTA    /    МАСТЕР"), MUTED)
                        .px_3()
                        .py_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::BOLD),
                )
                .child(display)
                .child(
                    label(crate::tr("   20      100       1k        10k   Гц"), MUTED)
                        .text_size(px(11.)),
                );
        }
        div().flex_none().w(px(SIDE_BAR)).h_full().child(
            div()
                .id("midi-tracks")
                .size_full()
                .overflow_y_scroll()
                .child(col),
        )
    }
    fn inspector(&self, cx: &Context<Self>, c: &Clip) -> Div {
        let mut r = row().h(px(40.)).px_2().bg(rgb(BAR));
        if !drums(c) {
            r = r.child(
                btn(
                    cx,
                    "note-list",
                    crate::tr("Ноты ▴"),
                    self.roll.list.is_some(),
                    |v, _, _| v.open_note_list(),
                )
                .px_1(),
            );
        }
        if let Some(((_, from), (_, to))) = self.piano_drag(c).and_then(|d| d.ramp()) {
            return r.child(label(
                crate::i18n::message(
                    "Velocity  {from} → {to}   ·   Esc — отменить",
                    &[format_args!("{from}"), format_args!("{to}")],
                ),
                GOLD,
            ));
        }
        if let Some(n) = self
            .piano_drag(c)
            .and_then(|d| d.lead())
            .or_else(|| self.roll.visible(c))
        {
            r = r.child(
                label(
                    crate::i18n::message(
                        "{}  ·  t {}  ·  длина {}  ·  атака {}  ×{}",
                        &[
                            format_args!("{}", name(n[1])),
                            format_args!("{}", n[0]),
                            format_args!("{}", n[2]),
                            format_args!("{}", n[3]),
                            format_args!("{}", self.roll.keys.len().max(1)),
                        ],
                    ),
                    GOLD,
                )
                .w(px(267.)),
            );
            for (i, text) in [
                "←",
                "→",
                "♭",
                "♯",
                crate::tr("Длина −"),
                crate::tr("Длина +"),
                crate::tr("Атака −"),
                crate::tr("Атака +"),
                crate::tr("К сетке"),
                crate::tr("Удалить"),
            ]
            .into_iter()
            .enumerate()
            {
                r = r.child(btn(cx, ("note", i), text, false, move |v, _, _| {
                    v.note_action(i);
                }));
            }
            if self.roll.keys.len() > 1
                && self
                    .roll
                    .lanes
                    .rows()
                    .any(|(_, kind)| kind == lanes::Lane::Velocity)
            {
                r = r.child(
                    label(crate::tr("Alt + протяжка · линия Velocity"), MUTED)
                        .truncate()
                        .text_size(px(11.)),
                );
            }
        } else {
            r = r.child(label(
                if drums(c) {crate::tr("ЛКМ · шаг    ПКМ · действия")}else{crate::tr("Потяните ноту или её край    ·    Shift · выделение мышью    ·    Ctrl · копия    ·    Alt · без сетки    ·    ПКМ · действия")},
                MUTED,
            ));
        }
        r
    }
    pub(super) fn piano(&self, cx: &Context<Self>, s: &State, w: &Window) -> Div {
        let c = self.roll.clip(s).unwrap();
        if let Some(editor) = &self.roll.source {
            return self.source_view(cx, s, w, editor);
        }
        let step = self.roll.step;
        let span = step * 16;
        let base = (self.roll.page * span).min((c.length - 1).max(0) / span * span);
        let width = (f32::from(w.viewport_size().width) - SIDE_BAR - KEY).max(1.);
        let scale = width / span as f32;
        let x = move |p: i64| (p - base) as f32 * scale;
        let drum = drums(c);
        let percussive = c.note_mode == "percussive";
        let [bottom, high] = self.roll.pitch_range(c);
        let count = if drum { 8 } else { high - bottom + 1 };
        let h = ((f32::from(w.viewport_size().height)
            - 366.
            - if self.roll.entry.is_some() { 34. } else { 0. }
            - if self.roll.lanes.extra.is_some() {
                64.
            } else {
                0.
            }
            - if s.cues.is_some() { 46. } else { 0. })
            / count as f32)
            .max(10.);
        let h = if self.roll.fit_notes && !drum {
            h.min(48.)
        } else {
            h
        };
        let grid = GridPos { base, scale, h };
        let (notes, keys) = self.note_preview(c);
        let at = s.snap.session.transport.tick;
        let play = s
            .music
            .clips
            .iter()
            .find(|b| b.source == c.source && (b.start..b.start + b.length).contains(&at))
            .map_or(-1, |b| at - b.start + b.offset - c.offset);
        let last_page = ((c.length - 1) / span).max(0);
        let focus = self
            .roll
            .selection
            .filter(|k| (base..base + span).contains(&k[0]))
            .or_else(|| {
                self.roll
                    .keys
                    .range([base, 0, 0, 0, 0, 0]..[base + span, 0, 0, 0, 0, 0])
                    .next()
                    .copied()
            })
            .map(|k| k[0]);
        let mut top = row().h(px(40.)).px_2().bg(rgb(BAR));
        let linked = s
            .music
            .clips
            .iter()
            .filter(|b| b.source == c.source)
            .count();
        let clips: Vec<_> = s
            .music
            .clips
            .iter()
            .enumerate()
            .filter(|(_, b)| b.track == c.track)
            .map(|(i, _)| i)
            .collect();
        let index = clips
            .iter()
            .position(|&i| i == self.roll.clip)
            .unwrap_or_default();
        top = top.child(btn(
            cx,
            "piano-panel",
            if self.roll.tools.open {
                crate::tr("‹ Партии")
            } else {
                crate::tr("Инспектор")
            },
            self.roll.tools.open,
            |v, _, _| v.roll.tools.open = !v.roll.tools.open,
        ));
        top = top.child(label(
            if c.locked {
                crate::tr("Только чтение").into()
            } else {
                crate::i18n::message("Связано × {linked}", &[format_args!("{linked}")])
            },
            if c.locked { RED } else { CYAN },
        ));
        for (j, &i) in clips.iter().enumerate().skip(index / 8 * 8).take(8) {
            let t = &s.music.clips[i];
            let active = (t.start..t.start + t.length).contains(&at);
            top = top.child(
                btn(
                    cx,
                    ("repeat", i),
                    format!("{}", j + 1),
                    t.id == c.id,
                    move |v, _, _| {
                        if let Some(c) = v.state.as_ref().and_then(|s| s.music.clips.get(i)) {
                            v.roll.choose(i, c);
                        }
                    },
                )
                .when(active, |b| b.border_color(rgb(GOLD))),
            );
        }
        if clips.len() > 8 {
            let next = clips.get(index / 8 * 8 + 8).copied().unwrap_or(clips[0]);
            top = top.child(btn(cx, "next-bank", "››", false, move |v, _, _| {
                if let Some(c) = v.state.as_ref().and_then(|s| s.music.clips.get(next)) {
                    v.roll.choose(next, c);
                }
            }));
        }
        top = top
            .child(self.tuning_button(cx, s))
            .child(self.source_button(cx))
            .child(self.note_mode_button(cx, c, width < 1120.))
            .when(!drum, |r| {
                r.child(btn(
                    cx,
                    "fit-notes",
                    if width < 1120. {
                        "↕"
                    } else {
                        crate::tr("По нотам")
                    },
                    self.roll.fit_notes,
                    |v, _, _| v.roll.fit_notes = !v.roll.fit_notes,
                ))
            })
            .child(div().flex_1())
            .child(self.sequence_button(cx, base))
            .child(self.step_button(cx, c, base, at))
            .child(label(crate::tr("Сетка"), MUTED))
            .child(btn(
                cx,
                "grid",
                format!("1/{}", 7680 / step),
                false,
                move |v, _, _| {
                    v.roll.step = match step {
                        480 => 240,
                        240 => 960,
                        _ => 480,
                    };
                    v.roll.page = grid_page(base, step, v.roll.step, focus);
                },
            ))
            .child(btn(cx, "earlier", "‹", false, move |v, _, _| {
                v.roll.page = (base / span - 1).max(0)
            }))
            .child(label(
                format!("{}–{}", base, (base + span).min(c.length)),
                INK,
            ))
            .child(btn(cx, "later", "›", false, move |v, _, _| {
                v.roll.page = (base / span + 1).min(last_page)
            }));
        if !drum {
            top = top
                .child(btn(cx, "lower", "−8va", false, move |v, _, _| {
                    v.roll.fit_notes = false;
                    v.roll.bottom = (bottom - 12).max(0)
                }))
                .child(btn(cx, "higher", "+8va", false, move |v, _, _| {
                    v.roll.fit_notes = false;
                    v.roll.bottom = (bottom + 12).min(103)
                }));
        }
        if let Some(editor) = &self.roll.tuning {
            return self.tuning_view(cx, s, top, editor, f32::from(w.viewport_size().width));
        }
        if self.roll.seq.open {
            return self.sequence_view(cx, s, c, top, linked);
        }
        let mut ruler = row()
            .h(px(27.))
            .bg(rgb(0x141619))
            .gap_0()
            .child(self.channel_button(cx, drum));
        for i in 0..16 {
            let p = base + step * i;
            let tick = c.start + p;
            let unit = 7680 / s.music.meter[1].max(1);
            let bar = unit * s.music.meter[0].max(1);
            let caption = if p >= c.length {
                String::new()
            } else if tick % unit == 0 {
                format!("  {} | {}", 1 + tick / bar, 1 + (tick % bar) / unit)
            } else {
                format!("   +{}", tick % unit)
            };
            ruler = ruler.child(
                label(caption, if tick % unit == 0 { INK } else { 0x889299 })
                    .when(p < c.length && (0..=1_000_000_000).contains(&tick), |b| {
                        b.cursor_pointer().hover(|a| a.bg(rgb(BAR))).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                if v.roll.entry.is_some() {
                                    v.step_seek(p);
                                } else {
                                    v.send(Action::Locate(tick));
                                }
                                cx.notify();
                            }),
                        )
                    })
                    .w(px(width / 16.))
                    .text_size(px(11.)),
            );
        }
        let mut lines = div().flex().flex_col().flex_none().relative();
        let mut lanes = stack().flex_none();
        for (index, kind) in self.roll.lanes.rows() {
            let mut dynamics = div()
                .h(px(64.))
                .bg(rgb(0x212528))
                .relative()
                .overflow_hidden()
                .flex_1();
            for i in 0..16 {
                dynamics = dynamics.child(line(width * i as f32 / 16., BAR));
            }
            if kind != lanes::Lane::Velocity {
                dynamics = self.event_lane(cx, c, grid, index, dynamics);
            } else {
                let geometry = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
                let target = geometry.clone();
                let ramp = self.piano_drag(c).and_then(|d| d.ramp());
                dynamics = dynamics
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                target.set(bounds);
                                if let Some((a, b)) = ramp {
                                    let at = |(tick, value): (i64, i64)| {
                                        point(
                                            bounds.left() + px(x(tick)),
                                            bounds.bottom() - px(value as f32 * VELOCITY_SCALE),
                                        )
                                    };
                                    let mut path = PathBuilder::stroke(px(1.5));
                                    path.move_to(at(a));
                                    path.line_to(at(b));
                                    if let Ok(p) = path.build() {
                                        window.paint_path(p, rgb(GOLD));
                                    }
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            if e.modifiers.alt {
                                cx.stop_propagation();
                                v.start_ramp(e.position, grid, geometry.get().bottom());
                                cx.notify();
                            }
                        }),
                    );
                let mut labels = std::collections::BTreeMap::<i64, Vec<String>>::new();
                for n in notes.iter().copied() {
                    if self.roll.shown(&n) && (base..base + span).contains(&n[0]) {
                        let on = keys.contains(&n);
                        let chord = labels.entry(n[0]).or_default();
                        let left = (x(n[0]) + 2. + 8. * chord.len() as f32).min(width - 7.);
                        chord.push(n[3].to_string());
                        dynamics = dynamics.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(px(left))
                                .h(px((n[3] as f32 * VELOCITY_SCALE).max(3.)))
                                .w(px(7.))
                                .cursor_row_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                        if e.modifiers.alt {
                                            return;
                                        }
                                        cx.stop_propagation();
                                        v.start_note(e, Some(n), n[1], grid, true);
                                        cx.notify()
                                    }),
                                )
                                .bg(rgb(if on {
                                    GOLD
                                } else {
                                    self.roll.note_color(n, CYAN)
                                })),
                        );
                    }
                }
                let mut labels = labels.into_iter().peekable();
                while let Some((tick, values)) = labels.next() {
                    let left = x(tick) + 3. + 8. * values.len() as f32;
                    let limit = labels.peek().map_or(width, |(t, _)| x(*t));
                    let text = values.join("/");
                    if left + text.len() as f32 * 6. + 4. <= limit {
                        dynamics = dynamics.child(
                            label(text, INK)
                                .absolute()
                                .top_0()
                                .left(px(left))
                                .text_size(px(11.)),
                        );
                    }
                }
            }
            lanes = lanes.child(
                row()
                    .gap_0()
                    .bg(rgb(0x26282a))
                    .child(self.lane_header(cx, c, index, base))
                    .child(dynamics),
            );
        }
        let rows: Vec<_> = if drum {
            PADS.iter().map(|&(k, n)| (k, n.to_owned())).collect()
        } else {
            (0..count)
                .map(|j| {
                    let k = high - j;
                    (k, name(k))
                })
                .collect()
        };
        let tonality = s
            .music
            .properties
            .as_ref()
            .and_then(|p| p.key.as_ref())
            .filter(|_| !drum);
        let scala = s
            .music
            .tuning
            .as_ref()
            .filter(|t| !drum && !t.scl.is_empty());
        for (key, title) in rows {
            let mapped = scala.and_then(|t| t.keys.get(key as usize));
            let tonic = mapped.map_or_else(
                || tonality.is_some_and(|k| i64::from(k.root) == key % 12),
                |r| r[0] == 2,
            );
            let outside = mapped.map_or_else(
                || tonality.is_some_and(|k| !k.contains(key as u8)),
                |r| r[0] < 0,
            );
            let title = match mapped {
                Some(_) if outside => format!("{title}  ×"),
                Some(r) => format!("{title}  {:+}", r[1]),
                None => title,
            };
            let black = !drum && matches!(key % 12, 1 | 3 | 6 | 8 | 10);
            let pos =
                move |p: Pixels| base + ((f32::from(p) - SIDE_BAR - KEY) / scale).floor() as i64;
            let mut lane = div()
                .relative()
                .flex_1()
                .h_full()
                .overflow_hidden()
                .cursor_crosshair()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if drum {
                            v.step_note(key, pos(e.position.x));
                        } else {
                            v.start_note(e, None, key, grid, false);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        v.note_menu(None, e.position);
                        cx.notify();
                    }),
                );
            for i in 0..16 {
                let p = base + i * step;
                let bg = if p >= c.length {
                    0x1d1e20
                } else if tonic {
                    if (p / 1920) % 2 == 0 {
                        0x3e4f45
                    } else {
                        0x495c50
                    }
                } else if outside {
                    if (p / 1920) % 2 == 0 {
                        0x303438
                    } else {
                        0x36393d
                    }
                } else if (p / 1920) % 2 == 0 {
                    if black { 0x303438 } else { 0x393e42 }
                } else if black {
                    0x383c40
                } else {
                    0x41464a
                };
                lane = lane.child(
                    div()
                        .absolute()
                        .left(px(x(p)))
                        .w(px(width / 16. - 1.))
                        .h_full()
                        .bg(rgb(bg)),
                );
            }
            for n in notes
                .iter()
                .filter(|n| {
                    self.roll.shown(n)
                        && n[1] == key
                        && (if percussive {
                            n[0] >= base
                        } else {
                            n[0] + n[2] > base
                        })
                        && n[0] < base + span
                })
                .copied()
            {
                let on = keys.contains(&n);
                let width = if percussive {
                    h.clamp(9., 17.)
                } else {
                    note_edit::note_width(n[2], scale)
                };
                let margin = if percussive {
                    ((h - width) / 2.).max(0.5)
                } else if drum {
                    4.
                } else {
                    0.5
                };
                let mut note = div()
                    .absolute()
                    .left(px(x(n[0])))
                    .top(px(margin))
                    .bottom(px(margin))
                    .when(percussive, |b| b.rounded(px(width * 0.5)))
                    .w(px(width))
                    .border_1()
                    .border_color(rgb(if on { 0xffe6aa } else { 0x311a1a }))
                    .bg(rgb(if on {
                        GOLD
                    } else if drum {
                        0xc9947c
                    } else {
                        self.roll
                            .note_color(n, 0x8c423e + ((n[3] as u32 * 86 / 127) << 16))
                    }))
                    .overflow_hidden()
                    .text_size(px(11.))
                    .text_color(rgb(if on { 0x1e1e1e } else { 0xfff0de }))
                    .pl_1()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.note_menu(Some(n), e.position);
                            cx.notify()
                        }),
                    );
                if !drum {
                    note = note
                        .cursor_move()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.start_note(e, Some(n), key, grid, false);
                                cx.notify()
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px((h - 4.) / 2.))
                                .h(px(1.))
                                .w(px((width - 2.) * n[3] as f32 / 127.))
                                .bg(rgb(0x261e1d)),
                        );

                    for left in [true, false].into_iter().filter(|_| !percussive) {
                        note = note.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .when(left, |b| b.left_0())
                                .when(!left, |b| b.right_0())
                                .w(px(note_edit::grip(width)))
                                .cursor_col_resize()
                                .when(on, |b| b.bg(rgba(0xffffff3c))),
                        );
                    }
                }
                lane = lane.child(note);
            }
            if let Some(rect) = self.note_rectangle(c, key) {
                lane = lane.child(rect);
            }
            if (base..base + span).contains(&play) {
                lane = lane.child(line(x(play), RED));
            }
            if let Some(e) = &self.roll.entry
                && (base..=base + span).contains(&e.cursor)
            {
                lane = lane.child(line(x(e.cursor).min(width - 1.), GOLD));
            }
            lines = lines.child(
                row()
                    .gap_0()
                    .h(px(h))
                    .border_b_1()
                    .border_color(rgb(0x242627))
                    .child(
                        label(
                            format!("  {title}"),
                            if (black && !tonic) || drum {
                                INK
                            } else {
                                0x15181a
                            },
                        )
                        .flex()
                        .items_center()
                        .w(px(KEY))
                        .h_full()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.preview_piano_key(key);
                                cx.notify();
                            }),
                        )
                        .text_size(px(if h < 16. { 10. } else { 12. }))
                        .bg(rgb(if tonic {
                            0x91bc87
                        } else if mapped.is_some() && outside {
                            if black { 0x41464a } else { 0x868c90 }
                        } else if black {
                            0x15181b
                        } else if drum {
                            BAR
                        } else {
                            0xd2d4d7
                        })),
                    )
                    .child(lane),
            );
        }
        let main = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(top)
            .children(self.step_strip(cx))
            .child(ruler)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("keys")
                    .overflow_y_scroll()
                    .child(lines),
            )
            .child(lanes)
            .child(self.inspector(cx, c))
            .relative()
            .children(self.event_editor(cx, c))
            .children(self.channel_panel(cx, c))
            .children(self.note_list(cx, c));
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(if self.roll.tools.open {
                self.note_tools(cx, c, linked)
            } else {
                self.instruments(cx, s, c)
            })
            .child(main)
    }
}

#[cfg(test)]
mod grid_tests {
    use super::grid_page;

    #[test]
    fn zoom_preserves_visible_lead_or_left_boundary_in_musical_ticks() {
        assert_eq!(grid_page(7680, 480, 240, Some(12_800)), 3);
        assert_eq!(grid_page(7680, 480, 240, Some(15_360)), 2);
        assert_eq!(grid_page(7680, 480, 240, Some(100)), 2);
        assert_eq!(grid_page(15_360, 240, 960, None), 1);
    }
}
