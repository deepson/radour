// SPDX-License-Identifier: GPL-3.0-or-later
//! Native position and range list. Reference: gtk2_ardour/location_ui.cc,
//! LocationEditRow and LocationUI at 22ed8656c2533e325322ff11831448e5123e0d4b.
//! Keep location IDs across owner updates. A draft rejects stale coordinates.
use super::*;
use auxiliary::Chrome;
use daw_control::engine::{Marker, MarkerKind, MidiScene};

// Like the GTK marker editor, display channel, bank and program from 1.
// Zero suppresses the corresponding bank or program message.
fn read_scene(text: &str) -> Option<MidiScene> {
    let mut fields = text.split_whitespace();
    let mut number = |lo, hi| {
        fields
            .next()?
            .parse::<i32>()
            .ok()
            .filter(|n| (lo..=hi).contains(n))
    };
    let channel = number(1, 16)? - 1;
    let bank = number(0, 16384)? - 1;
    let program = number(0, 128)? - 1;
    fields.next().is_none().then_some(MidiScene {
        channel,
        bank,
        program,
    })
}

fn scene_text(scene: &MidiScene) -> String {
    format!(
        "{} {} {}",
        scene.channel + 1,
        scene.bank + 1,
        scene.program + 1
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    MidiScene,
    Disc(&'static str),
    Name,
    Start,
    End,
    Length,
}
impl Field {
    fn value(self, m: &Marker) -> String {
        match self {
            Self::Disc(key) => m
                .cd_info
                .as_ref()
                .and_then(|d| d.get(key))
                .cloned()
                .unwrap_or_default(),
            Self::MidiScene => m.midi_scene.as_ref().map(scene_text).unwrap_or_default(),
            Self::Name => m.name.clone(),
            Self::Start => m.frame.to_string(),
            Self::End => m.end.to_string(),
            Self::Length => (m.end - m.frame).to_string(),
        }
    }
    fn bounds(self, m: &Marker, n: i64, limit: i64) -> Option<(i64, i64)> {
        let (a, b) = match self {
            Self::Start if m.kind != MarkerKind::Range => (n, n),
            Self::Start => (n, m.end),
            Self::End => (m.frame, n),
            Self::Length => (m.frame, m.frame.checked_add(n)?),
            Self::Name | Self::Disc(_) | Self::MidiScene => return None,
        };
        (a >= 0 && b <= limit && a <= b && (m.kind != MarkerKind::Range || b > a)).then_some((a, b))
    }
}
struct Draft {
    old: Marker,
    field: Field,
    text: String,
    replace: bool,
    error: bool,
}
pub(super) struct Locations {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    draft: Option<Draft>,
    samples: bool,
    scroll: [usize; 2],
}
impl auxiliary::Companion for Locations {
    const TITLE: &'static str = "Radour · Позиции";
    const MIN: (f32, f32) = (740., 348.);
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.locations
    }
    fn initial(_: &State) -> (f32, f32) {
        (888., 512.)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            draft: None,
            samples: false,
            scroll: [0, 0],
        }
    }
}

fn locations(s: &State, range: bool) -> Vec<&Marker> {
    let list = if range {
        &s.music.ranges
    } else {
        &s.music.markers
    };
    let mut entries: Vec<_> = list
        .iter()
        .filter(|m| cycle::special(&s.music, m).is_none())
        .chain(
            s.music
                .hidden_locations
                .iter()
                .filter(|m| (m.kind == MarkerKind::Range) == range),
        )
        .collect();
    entries.sort_by_key(|m| (m.frame, m.end));
    entries
}
fn send_bounds(v: &mut Live, m: &Marker, field: Field, n: i64) -> bool {
    let Some(s) = v.state.as_ref() else {
        return false;
    };
    let Some((a, b)) = field.bounds(m, n, s.snap.session.end) else {
        v.status = crate::tr("Проверьте границы и длину диапазона").into();
        return false;
    };
    if m.frame == a && m.end == b {
        return true;
    }
    if let Some(looping) = cycle::special(&s.music, m) {
        v.set_transport_range(looping, a, b)
    } else {
        v.send(Action::Music(
            json!({"op":"location.move","id":m.id,"start":a,"end":b}),
        ));
    }
    true
}
fn create(v: &mut Live, range: bool) {
    let Some(s) = v.state.as_ref() else { return };
    let session = &s.snap.session;
    let here = session.transport.sample.max(0).min(session.end);
    let extent = || {
        let rate = i64::from(s.model.rate);
        let a = here.min((session.end - rate).max(0));
        (a, (a + rate).min(session.end))
    };
    let (a, b) = if range {
        v.edit_extent(s).unwrap_or_else(extent)
    } else {
        (here, here)
    };
    let prefix = if range {
        crate::tr("Диапазон ")
    } else {
        "mark"
    };
    let taken = s
        .music
        .markers
        .iter()
        .chain(&s.music.ranges)
        .chain(&s.music.hidden_locations)
        .map(|m| m.name.as_str())
        .collect::<HashSet<_>>();
    let name = (1..)
        .map(|i| format!("{prefix}{i}"))
        .find(|n| !taken.contains(n.as_str()))
        .unwrap();
    v.send(Action::Music(
        json!({"op":"location.add","start":a,"end":b,"name":name}),
    ))
}
fn clock_label(bbt: Option<[i64; 3]>, sample: i64, samples: bool) -> String {
    if !samples && let Some([bar, beat, tick]) = bbt {
        return format!("{bar:03}|{beat:02}|{tick:04}");
    }
    sample.to_string()
}

impl Locations {
    fn edit(&mut self, cx: &mut Context<Self>, apply: impl FnOnce(&mut Live)) {
        self.draft = None;
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                apply(v);
                cx.notify()
            }
        });
        cx.notify();
    }
    fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(mut d) = self.draft.take() else {
            return;
        };
        let ok = self
            .owner
            .update(cx, |v, cx| {
                if v.failed || v.closing || v.waiting {
                    return false;
                }
                let Some(s) = v.state.as_ref() else {
                    return false;
                };
                let m = &s.music;
                if !m
                    .markers
                    .iter()
                    .chain(&m.ranges)
                    .chain(&m.cycle)
                    .chain(&m.punch_range)
                    .any(|p| same(p, &d.old) && (d.field != Field::MidiScene || p.kind==MarkerKind::Position))
                {
                    return false;
                }
                cx.notify();
                if d.field == Field::MidiScene {
                    let Some(scene)=read_scene(&d.text) else {
                        return false;
                    };
                    if d.old.midi_scene.as_ref()!=Some(&scene) {
                        v.send(Action::Music(json!({"op":"location.midi_scene","id":d.old.id,
                            "channel":scene.channel,"bank":scene.bank,"program":scene.program})));
                    }
                    true
                } else if let Field::Disc(key)=d.field {
                    v.send(Action::Music(json!({"op":"location.cd_text","id":d.old.id,"key":key,"value":d.text.trim()})));
                    true
                }else if d.field == Field::Name {
                    let name = d.text.trim();
                    if name.is_empty() {
                        return false;
                    }
                    if name != d.old.name {
                        v.send(Action::Music(
                            json!({"op":"location.rename","id":d.old.id,"name":name}),
                        ));
                    }
                    true
                } else {
                    d.text
                        .trim()
                        .parse::<i64>()
                        .is_ok_and(|value| send_bounds(v, &d.old, d.field, value))
                }
            })
            .unwrap_or(false);
        if !ok {
            d.error = true;
            self.draft = Some(d)
        }
        cx.notify()
    }
    fn keys(&mut self, k: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if key == "escape" {
            if self.draft.take().is_none() {
                w.remove_window()
            }
        } else if matches!(key, "l" | "д") && k.modifiers.alt {
            w.remove_window();
        } else if let Some(d) = self.draft.as_mut() {
            d.error = false;
            if key == "enter" || key == "return" {
                self.accept(cx);
            } else if ctrl && matches!(key, "a" | "ф") {
                d.replace = true
            } else if ctrl && matches!(key, "c" | "с") {
                cx.write_to_clipboard(ClipboardItem::new_string(d.text.clone()))
            } else if matches!(key, "backspace" | "delete") {
                if d.replace {
                    d.text.clear()
                } else {
                    d.text.pop();
                }
                d.replace = false;
            } else {
                let input = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else if key == "space" {
                    Some(" ".into())
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.to_string()))
                };
                if let Some(text) = input {
                    let text = text.trim_end_matches(['\r', '\n']);
                    if !text.is_empty()
                        && !text.chars().any(|c| c.is_control())
                        && (matches!(d.field, Field::Name | Field::Disc(_))
                            || text.bytes().all(|c| {
                                c.is_ascii_digit() || (d.field == Field::MidiScene && c == b' ')
                            }))
                    {
                        if d.replace {
                            d.text.clear()
                        }
                        d.replace = false;
                        let limit: usize = match d.field {
                            Field::Disc("isrc") => 12,
                            Field::Disc(_) => 100,
                            _ => 128,
                        };
                        d.text.extend(
                            text.chars()
                                .take(limit.saturating_sub(d.text.chars().count())),
                        );
                    }
                }
            }
        } else {
            match key {
                "space" => self.edit(cx, Live::toggle),
                "z" | "я" if ctrl => self.edit(cx, |v| v.send(Action::Undo)),
                "r" | "к" if ctrl => self.edit(cx, |v| v.send(Action::Redo)),
                _ => return,
            }
        }
        cx.notify()
    }
    fn button(
        ui: Chrome,
        cx: &Context<Self>,
        text: &str,
        width: f32,
        on: bool,
        f: impl Fn(&mut Live) + 'static,
    ) -> Div {
        ui.control(text.to_owned(), on)
            .px_0()
            .whitespace_nowrap()
            .w(px(width))
            .flex_none()
            .text_size(px(11.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.edit(cx, &f)
                }),
            )
    }
    fn cell(
        &self,
        ui: Chrome,
        cx: &Context<Self>,
        m: &Marker,
        field: Field,
        caption: String,
    ) -> Div {
        let draft = self
            .draft
            .as_ref()
            .filter(|d| d.old.id == m.id && d.field == field);
        let caption = draft.map_or(caption, |d| {
            if d.replace {
                d.text.clone()
            } else {
                format!("{}│", d.text)
            }
        });
        let name = matches!(field, Field::Name | Field::Disc(_));
        let old = m.clone();
        label(
            caption,
            if m.hidden {
                ui.sub
            } else if name {
                ui.text
            } else {
                ui.mint()
            },
        )
        .min_w_0()
        .h(px(20.))
        .px(px(2.))
        .line_height(px(18.))
        .text_size(px(11.))
        .truncate()
        .bg(rgb(if draft.is_some_and(|d| d.replace) {
            ui.hot()
        } else {
            ui.dark
        }))
        .border_1()
        .border_color(rgb(if draft.is_some() { ui.accent } else { ui.edge }))
        .when(name, |b| b.flex_1())
        .when(!name, |b| {
            b.w(px(if field == Field::MidiScene { 132. } else { 82. }))
                .flex_none()
                .text_center()
                .font_family("DejaVu Sans Mono")
        })
        .when(m.editable, |b| {
            b.cursor_text()
                .hover(move |b| b.border_color(rgb(ui.accent)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        v.draft = Some(Draft {
                            old: old.clone(),
                            field,
                            text: field.value(&old),
                            replace: true,
                            error: false,
                        });
                        cx.notify()
                    }),
                )
        })
    }
    fn endpoint(&self, ui: Chrome, cx: &Context<Self>, m: &Marker, end: bool) -> Div {
        let field = if end { Field::End } else { Field::Start };
        let (sample, bbt) = if end {
            (m.end, m.end_bbt)
        } else {
            (m.frame, m.bbt)
        };
        let old = m.clone();
        pack()
            .flex_none()
            .child(Self::button(
                ui,
                cx,
                crate::tr("Перейти"),
                50.,
                false,
                move |v| v.send(Action::Seek(sample)),
            ))
            .child(self.cell(ui, cx, m, field, clock_label(bbt, sample, self.samples)))
            .child(if m.editable {
                Self::button(
                    ui,
                    cx,
                    crate::tr("По указателю"),
                    80.,
                    false,
                    move |v| {
                        if let Some(s) = &v.state {
                            let now = s.snap.session.transport.sample;
                            send_bounds(v, &old, field, now);
                        }
                    },
                )
            } else {
                label(crate::tr("По указателю"), ui.sub)
                    .text_center()
                    .w(px(80.))
                    .text_size(px(11.))
            })
    }
    fn row(&self, ui: Chrome, cx: &Context<Self>, m: &Marker) -> Div {
        let mut line = pack()
            .w_full()
            .h(px(23.))
            .flex_none()
            .child(self.endpoint(ui, cx, m, false));
        let (a, b) = (m.frame, m.end);
        if m.kind == MarkerKind::Range {
            line = line.child(self.endpoint(ui, cx, m, true)).child(self.cell(
                ui,
                cx,
                m,
                Field::Length,
                (b - a).to_string(),
            ));
        }
        if m.kind == MarkerKind::Cue {
            line = line.child(label("Cue", ui.accent).text_size(px(11.)))
        }
        line = line.child(self.cell(ui, cx, m, Field::Name, m.name.clone()));
        if m.kind == MarkerKind::Range {
            line = line.child(Self::button(
                ui,
                cx,
                crate::tr("Выделить"),
                58.,
                false,
                move |v| {
                    if let Err(e) = v.timeline_span(a, b) {
                        v.status = e
                    }
                },
            ));
        }
        if m.kind == MarkerKind::Position && (m.configurable || m.midi_scene.is_some()) {
            let text = m.midi_scene.as_ref().map_or_else(
                || crate::tr("Сцена MIDI…").into(),
                |sc| format!("MIDI · {}", scene_text(sc)),
            );
            line = line.child(self.cell(ui, cx, m, Field::MidiScene, text));
        }
        if m.configurable && m.kind != MarkerKind::Cue {
            for (key, caption, width, on, active) in [
                (
                    "cd",
                    "CD",
                    26.,
                    m.cd_info.is_some(),
                    m.kind != MarkerKind::Section,
                ),
                (
                    "section",
                    crate::tr("Аранж."),
                    46.,
                    m.kind == MarkerKind::Section,
                    m.cd_info.is_none(),
                ),
            ] {
                if key == "section" && m.kind == MarkerKind::Range {
                    continue;
                }
                let id = m.id.clone();
                line = line.child(if active && m.editable && m.midi_scene.is_none() {
                    Self::button(ui, cx, caption, width, on, move |v| {
                        v.send(Action::Music(
                            json!({"op":"location.flag","id":id,"flag":key,"enabled":!on}),
                        ))
                    })
                } else {
                    label(caption, if on { ui.mint() } else { ui.sub })
                        .text_center()
                        .w(px(width))
                });
            }
        }
        if m.configurable {
            for (key, name, on) in [
                ("hidden", crate::tr("Скрыть"), m.hidden),
                ("locked", crate::tr("Блок"), m.locked),
            ] {
                let id = m.id.clone();
                line = line.child(Self::button(ui, cx, name, 46., on, move |v| {
                    v.send(Action::Music(
                        json!({"op":"location.flag","id":id,"flag":key,"enabled":!on}),
                    ))
                }));
            }
        }
        if m.editable {
            let id = m.id.clone();
            line = line.child(Self::button(ui, cx, "×", 19., false, move |v| {
                v.send(Action::Music(json!({"op":"location.remove","id":id})))
            }));
        } else {
            line = line.child(label("×", ui.sub).w(px(19.)).text_center());
        }
        line
    }
    fn disc_row(&self, ui: Chrome, cx: &Context<Self>, m: &Marker) -> Div {
        let mut line = pack().w_full().h(px(23.)).pl(px(12.)).flex_none();
        let Some(info) = m.cd_info.as_ref() else {
            return line;
        };
        for (caption, key) in [
            ("ISRC", "isrc"),
            (crate::tr("Исполнитель"), "performer"),
            (crate::tr("Композитор"), "composer"),
        ] {
            let field = Field::Disc(key);
            line = line
                .child(label(caption, ui.text).text_size(px(11.)))
                .child(self.cell(ui, cx, m, field, field.value(m)));
        }
        for (caption, key, width) in [
            ("SCMS", "scms", 42.),
            (crate::tr("Пред. акцент"), "preemph", 86.),
        ] {
            let id = m.id.clone();
            let on = info.contains_key(key);
            line = line.child(if m.editable {
                Self::button(ui, cx, caption, width, on, move |v| {
                    v.send(Action::Music(
                    json!({"op":"location.cd_text","id":id,"key":key,"value":if on{""}else{"on"}})))
                })
            } else {
                label(caption, if on { ui.mint() } else { ui.sub })
                    .text_center()
                    .w(px(width))
            });
        }
        line
    }
    fn section(&self, ui: Chrome, cx: &Context<Self>, s: &State, range: bool, height: f32) -> Div {
        let list = locations(s, range);
        let session = &s.snap.session;
        let mut entries = stack()
            .w_full()
            .px(px(2.))
            .flex_1()
            .overflow_hidden()
            .bg(rgb(ui.base));
        let slot = usize::from(range);
        let count = list.len() + slot;
        let lines = count + list.iter().filter(|m| m.cd_info.is_some()).count();
        let rows = ((height - 24.) / 23.).floor().max(1.) as usize;
        let cap = lines.saturating_sub(rows);
        let first = self.scroll[slot].min(cap);
        let name = if range {
            crate::tr("Диапазоны")
        } else {
            crate::tr("Пометки")
        };
        let caption = if cap == 0 {
            format!("{name}  ·  {count}")
        } else {
            crate::i18n::message(
                "{name}  ·  {count}     Строки {}–{} из {lines}",
                &[
                    format_args!("{name}"),
                    format_args!("{count}"),
                    format_args!("{}", first + 1),
                    format_args!("{}", first + rows),
                    format_args!("{lines}"),
                ],
            )
        };
        if range && first == 0 {
            let (start, end) = (session.start, session.end);
            let clocks = s.music.bounds_bbt;
            entries = entries.child(
                pack()
                    .h(px(23.))
                    .flex_none()
                    .child(Self::button(
                        ui,
                        cx,
                        crate::tr("Перейти"),
                        50.,
                        false,
                        move |v| v.session_edge(false),
                    ))
                    .child(
                        label(
                            clock_label(clocks.map(|b| b[0]), start, self.samples),
                            ui.mint(),
                        )
                        .w(px(82.))
                        .text_size(px(11.))
                        .text_center()
                        .bg(rgb(ui.dark)),
                    )
                    .child(label(crate::tr("Начало"), ui.sub).w(px(80.)))
                    .child(Self::button(
                        ui,
                        cx,
                        crate::tr("Перейти"),
                        50.,
                        false,
                        move |v| v.session_edge(true),
                    ))
                    .child(
                        label(
                            clock_label(clocks.map(|b| b[1]), end, self.samples),
                            ui.mint(),
                        )
                        .w(px(82.))
                        .text_size(px(11.))
                        .text_center()
                        .bg(rgb(ui.dark)),
                    )
                    .child(label(crate::tr("Конец"), ui.sub).w(px(80.)))
                    .child(
                        label((end - start).to_string(), ui.mint())
                            .w(px(82.))
                            .text_size(px(11.))
                            .text_center()
                            .bg(rgb(ui.dark)),
                    )
                    .child(label(crate::tr("Сессия"), ui.text).flex_1())
                    .child(Self::button(
                        ui,
                        cx,
                        crate::tr("Выделить"),
                        58.,
                        false,
                        move |v| {
                            let _ = v.timeline_span(start, end);
                        },
                    )),
            );
        }
        for (m, details) in list
            .into_iter()
            .flat_map(|m| {
                std::iter::once((m, false)).chain(m.cd_info.is_some().then_some((m, true)))
            })
            .skip(first.saturating_sub(slot))
            .take(rows - usize::from(range && first == 0))
        {
            entries = entries.child(if details {
                self.disc_row(ui, cx, m)
            } else {
                self.row(ui, cx, m)
            });
        }
        stack()
            .w_full()
            .h(px(height))
            .flex_none()
            .child(
                label(caption, ui.text)
                    .line_height(px(24.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD),
            )
            .child(entries)
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                let dy = f32::from(e.delta.pixel_delta(px(28.)).y);
                if dy != 0. && v.draft.is_none() {
                    v.scroll[slot] = if dy < 0. {
                        (first + 1).min(cap)
                    } else {
                        first.saturating_sub(1)
                    };
                    cx.notify()
                }
            }))
    }
    fn transport(&self, ui: Chrome, cx: &Context<Self>, m: Option<&Marker>, looping: bool) -> Div {
        let mut line = pack().h(px(23.)).flex_none().child(
            label(
                if looping {
                    crate::tr("Петля")
                } else {
                    crate::tr("Врезка")
                },
                ui.text,
            )
            .w(px(56.)),
        );
        if let Some(marker) = m {
            let mut view = marker.clone();
            view.kind = MarkerKind::Range;
            line = line
                .child(self.endpoint(ui, cx, &view, false))
                .child(self.endpoint(ui, cx, &view, true))
                .child(self.cell(
                    ui,
                    cx,
                    &view,
                    Field::Length,
                    (view.end - view.frame).to_string(),
                ));
        } else {
            line = line.child(label(crate::tr("Границы не заданы"), ui.sub).flex_1());
        }
        line.child(Self::button(
            ui,
            cx,
            crate::tr("По выделению"),
            94.,
            false,
            move |v| v.transport_action(if looping { "set_loop" } else { "set_punch" }),
        ))
    }
}
fn same(m: &Marker, old: &Marker) -> bool {
    m.id == old.id
        && m.frame == old.frame
        && m.end == old.end
        && m.editable
        && m.name == old.name
        && m.cd_info == old.cd_info
        && m.midi_scene == old.midi_scene
}
impl Render for Locations {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return stack().size_full();
        };
        let live = owner.read(cx);
        let ui = Chrome::from_live(live);
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(ui.panel))
            .text_size(px(11.))
            .border_1()
            .border_color(rgb(ui.edge))
            .px(px(5.))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| v.keys(&k.keystroke, w, cx)))
            .child(
                ui.bar(25.)
                    .child(ui.title(crate::tr("Позиции   ·   Диапазоны петель и врезок")))
                    .child(
                        label(
                            if self.samples {
                                crate::tr("Сэмплы")
                            } else {
                                crate::tr("Такты:Доли")
                            },
                            ui.mint(),
                        )
                        .w(px(84.))
                        .text_center()
                        .bg(rgb(ui.dark))
                        .cursor_pointer()
                        .line_height(px(19.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                v.samples = !v.samples;
                                cx.notify()
                            }),
                        ),
                    )
                    .child(ui.close()),
            );
        let Some(s) = live.state.as_ref() else {
            return body;
        };
        let h = ((f32::from(w.viewport_size().height) - 126.) * 0.5)
            .floor()
            .max(48.);
        let status = if let Some(d) = self.draft.as_ref() {
            if d.error {
                crate::tr(
                    "Проверьте значение и границы. Если метка изменилась, нажмите Esc и выберите её заново.",
                )
            } else if d.field == Field::MidiScene {
                crate::tr(
                    "Сцена MIDI   ·   канал 1–16   банк 0–16384   программа 0–128   ·   Разделяйте пробелом. 0 пропускает команду, два нуля снимают сцену.",
                )
            } else if matches!(d.field, Field::Disc(_)) {
                crate::tr("Сведения о CD   ·   Enter применить   ·   Esc отменить")
            } else if d.field == Field::Name {
                crate::tr("Имя   ·   Enter применить   ·   Esc отменить")
            } else {
                crate::tr("Точное значение в сэмплах   ·   Enter применить   ·   Esc отменить")
            }
        } else {
            live.status.as_str()
        };
        body = body
            .child(self.transport(ui, cx, s.music.cycle.as_ref(), true))
            .child(self.transport(ui, cx, s.music.punch_range.as_ref(), false))
            .child(self.section(ui, cx, s, false, h))
            .child(self.section(ui, cx, s, true, h))
            .child(
                label(
                    status.to_owned(),
                    if self.draft.is_some() {
                        ui.accent
                    } else {
                        ui.sub
                    },
                )
                .truncate()
                .line_height(px(22.))
                .text_size(px(11.)),
            )
            .child(
                pack()
                    .h(px(25.))
                    .flex_none()
                    .child(
                        Self::button(
                            ui,
                            cx,
                            crate::tr("Вставить маркер"),
                            158.,
                            false,
                            |v| create(v, false),
                        )
                        .flex_1(),
                    )
                    .child(
                        Self::button(
                            ui,
                            cx,
                            crate::tr("Создать диапазон"),
                            158.,
                            false,
                            |v| create(v, true),
                        )
                        .flex_1(),
                    )
                    .child(
                        label("◢", ui.sub)
                            .w(px(18.))
                            .text_right()
                            .on_mouse_down(MouseButton::Left, |_, w, _| {
                                w.start_window_resize(ResizeEdge::BottomRight)
                            }),
                    ),
            );
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{read_scene, scene_text};

    #[test]
    fn marker_scene_numbers_match_gtk() {
        for (value, ch, bank, program) in [
            ("1 0 0", 0, -1, -1),
            ("16 16384 128", 15, 16383, 127),
            ("13 259 11", 12, 258, 10),
        ] {
            let patch = read_scene(value).unwrap();
            assert_eq!(
                (patch.channel, patch.bank, patch.program),
                (ch, bank, program)
            );
            assert_eq!(scene_text(&patch), value);
        }
        for bad in [
            "",
            "13",
            "0 1 1",
            "17 0 1",
            "1 0 129",
            "1 16385 128",
            "1 2 3 4",
            "1 -1 0",
        ] {
            assert!(read_scene(bad).is_none());
        }
    }
}
