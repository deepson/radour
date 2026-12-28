// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
mod recording;
const SIDE: f32 = 214.;
const BG: u32 = 0x292a2c;
const BAR: u32 = 0x393b3e;
const INK: u32 = 0xe6e8ed;
const DIM: u32 = 0xb9bec6;
const GREEN: u32 = 0x9bd786;
const AMBER: u32 = 0xf5c77e;
const RED: u32 = 0xf04b43;

pub(in crate::ardour) fn row() -> Div {
    div().flex().flex_none().items_center().gap_1()
}
pub(in crate::ardour) fn label(text: impl Into<SharedString>, color: u32) -> Div {
    div().text_color(rgb(color)).child(text.into())
}
fn btn(
    cx: &Context<Editor>,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    on: bool,
    f: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(26.))
        .px_2()
        .border_1()
        .border_color(rgb(0x151617))
        .rounded_sm()
        .bg(rgb(if on { GREEN } else { 0x46484c }))
        .text_color(rgb(if on { 0x111912 } else { INK }))
        .cursor_pointer()
        .hover(move |b| b.bg(rgb(if on { 0xb3ec9f } else { 0x5a5d63 })))
        .on_click(cx.listener(move |v, _, w, cx| {
            f(v, w, cx);
            v.focus.focus(w, cx);
            cx.notify()
        }))
        .child(text.into())
}
pub(in crate::ardour) fn clock(frame: u64, rate: u32) -> String {
    let t = (frame as u128 * 1000) / rate as u128;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        t / 3600000,
        t / 60000 % 60,
        t / 1000 % 60,
        t % 1000
    )
}
pub(in crate::ardour) fn tint(c: u32, bg: u32, weight: u32) -> u32 {
    [0, 8, 16]
        .iter()
        .map(|s| ((((c >> s) & 255) * weight + ((bg >> s) & 255) * (100 - weight)) / 100) << s)
        .sum()
}
#[derive(Clone, Copy)]
struct Scale {
    start: u64,
    len: u64,
    width: f32,
}
impl Scale {
    fn x(self, frame: u64) -> f32 {
        (((frame as f64 - self.start as f64) / self.len as f64) * self.width as f64) as f32
    }
    fn time(self, x: Pixels) -> u64 {
        self.start
            + (((f32::from(x) - SIDE) / self.width).clamp(0., 1.) as f64 * self.len as f64).round()
                as u64
    }
    fn ticks(self, rate: u32) -> Vec<(f32, String)> {
        let min = 125. * self.len as f64 / (rate as f64 * self.width as f64);
        let unit = 10f64.powf(min.log10().floor());
        let delta = ([1., 2., 5., 10.]
            .into_iter()
            .map(|f| unit * f)
            .find(|&v| v >= min)
            .unwrap_or(unit * 10.)
            * rate as f64)
            .round()
            .max(1.) as u64;
        (self.start.div_ceil(delta) * delta..self.start + self.len)
            .step_by(delta as usize)
            .map(|p| (self.x(p), clock(p, rate)))
            .collect()
    }
}
fn line(x: f32, c: u32) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top_0()
        .bottom_0()
        .w(px(1.))
        .bg(rgb(c))
}

impl Editor {
    fn perform(&mut self, cmd: &str, args: Value) {
        if let Err(e) = self.command(cmd, args) {
            self.status = e.to_string()
        }
    }
    fn key(&mut self, k: &KeyDownEvent) {
        let key = &k.keystroke;
        if self.importing.is_some() {
            return;
        }
        if self.recording.is_some() {
            if key.key == "space" && !k.is_held {
                self.take_action()
            }
            return;
        }
        if self.confirm {
            if key.key == "escape" {
                self.confirm = false
            }
            return;
        }
        let ctrl = key.modifiers.control || key.modifiers.platform;
        let shift = key.modifiers.shift;
        match (ctrl, key.key.as_str()) {
            (true, "s" | "ы") if !k.is_held => self.save(),
            (true, "z" | "я") if !shift => self.perform("edit.undo", json!({})),
            (true, "z" | "я" | "y" | "н") => self.perform("edit.redo", json!({})),
            (false, "space") if !k.is_held => self.play(!self.playing()),
            (false, "left" | "right") if shift => self.perform(
                "region.nudge",
                json!({"ms":if key.key=="left"{-10}else{10}}),
            ),
            (false, "left" | "right") => self.navigate(key.key == "right"),
            (false, "up" | "down") => self.perform(
                "region.gain",
                json!({"delta_db":if key.key=="up"{1}else{-1}}),
            ),
            (false, "m" | "ь") if !k.is_held => self.perform(
                "region.mute",
                json!({"muted":!self.session.regions[self.selected].state.muted}),
            ),
            (false, "home") => self.seek(0),
            (false, "-" | "=" | "+") => self.zoom(key.key != "-"),
            (false, "0") => self.fit(),
            _ => (),
        }
    }
    fn title(&self, cx: &Context<Self>) -> Div {
        row()
            .h(px(35.))
            .px_2()
            .bg(rgb(BG))
            .child(
                row()
                    .h_full()
                    .flex_1()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |e, w, _| {
                        if e.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    })
                    .child(
                        label("RUDOUR", GREEN)
                            .font_weight(FontWeight::BOLD)
                            .flex_none(),
                    )
                    .child(
                        label(
                            crate::i18n::message(
                                "    /    {}{}    ·    Монтаж",
                                &[
                                    format_args!("{}", self.session.name),
                                    format_args!(
                                        "{}",
                                        if self.session.dirty() { " *" } else { "" }
                                    ),
                                ],
                            ),
                            INK,
                        )
                        .truncate(),
                    ),
            )
            .child(label(
                crate::i18n::message(
                    "{} Гц    ·    {}    ",
                    &[
                        format_args!("{}", self.session.rate),
                        format_args!("{}", self.backend),
                    ],
                ),
                DIM,
            ))
            .when(self.input.is_some(), |b| {
                b.child(
                    btn(
                        cx,
                        "take",
                        match self.input {
                            Some(Input::Mic { guide: None, .. }) => crate::tr("● Записать дубль"),
                            Some(Input::Mic { guide: Some(_), .. }) => {
                                crate::tr("● Под фонограмму")
                            }
                            _ => crate::tr("+ Дубль из WAV"),
                        },
                        false,
                        |v, _, _| v.take_action(),
                    )
                    .text_color(rgb(AMBER)),
                )
            })
            .child(btn(
                cx,
                "save",
                if self.saving.is_some() {
                    crate::tr("Копирование…")
                } else {
                    crate::tr("Сохранить копию")
                },
                self.session.dirty(),
                |v, _, _| v.save(),
            ))
            .child(btn(cx, "min", "—", false, |_, w, _| w.minimize_window()))
            .child(btn(cx, "max", "□", false, |_, w, _| w.zoom_window()))
            .child(btn(cx, "close", "×", false, |v, w, _| {
                if v.can_close() {
                    w.remove_window()
                }
            }))
    }
    fn transport(&self, cx: &Context<Self>) -> Div {
        row()
            .h(px(46.))
            .px_2()
            .bg(rgb(BAR))
            .child(btn(cx, "home", "|◀", false, |v, _, _| v.seek(0)))
            .child(btn(
                cx,
                "play",
                if self.playing() {
                    crate::tr("Ⅱ  Пауза")
                } else {
                    crate::tr("▶  Пуск")
                },
                self.playing(),
                |v, _, _| v.play(!v.playing()),
            ))
            .child(btn(cx, "stop", "■", false, |v, _, _| {
                v.stop();
                v.select(v.selected)
            }))
            .child(
                label(clock(self.pos(), self.session.rate), 0x92db56)
                    .text_size(px(21.))
                    .font_family("monospace")
                    .bg(rgb(0x101212))
                    .px_3()
                    .rounded_sm(),
            )
            .child(label(
                if self.solo.is_none() {
                    crate::tr("   Сухая сумма")
                } else {
                    crate::tr("   Соло дорожки")
                },
                AMBER,
            ))
            .child(label(crate::tr(" · моно без плагинов"), DIM))
            .child(div().flex_1())
            .child(btn(
                cx,
                "hidden",
                crate::i18n::message(
                    "Скрытые · {}",
                    &[format_args!(
                        "{}",
                        self.session.tracks.iter().filter(|t| t.hidden).count()
                    )],
                ),
                self.show_hidden,
                |v, _, _| {
                    v.show_hidden = !v.show_hidden;
                    if !v.show_hidden {
                        if v.solo.is_some_and(|i| v.session.tracks[i].hidden) {
                            v.stop();
                            v.solo = None
                        }
                        if v.session
                            .tracks
                            .iter()
                            .any(|t| t.hidden && t.regions.contains(&v.selected))
                        {
                            if let Some(i) = v
                                .session
                                .tracks
                                .iter()
                                .filter(|t| !t.hidden)
                                .find_map(|t| t.regions.clone().next())
                            {
                                v.select(i)
                            } else {
                                v.show_hidden = true
                            }
                        }
                    }
                    v.fit()
                },
            ))
            .child(btn(cx, "out", "−", false, |v, _, _| v.zoom(false)))
            .child(btn(cx, "in", "+", false, |v, _, _| v.zoom(true)))
            .child(btn(cx, "fit", crate::tr("Всё"), false, |v, _, _| {
                v.fit()
            }))
    }
    fn tools(&self, cx: &Context<Self>) -> Div {
        let r = &self.session.regions[self.selected];
        let op = |name: &'static str, text: &'static str, id: &'static str, args: Value| {
            btn(cx, name, text, false, move |v, _, _| {
                v.perform(id, args.clone())
            })
        };
        row()
            .h(px(38.))
            .px_2()
            .bg(rgb(0x303235))
            .child(btn(cx, "prev", "◀", false, |v, _, _| v.navigate(false)))
            .child(btn(cx, "next", "▶", false, |v, _, _| v.navigate(true)))
            .child(
                label(format!("   {}", r.name), INK)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(label(
                crate::i18n::message("  {} кан.    ", &[format_args!("{}", r.channels.len())]),
                DIM,
            ))
            .child(op(
                "earlier",
                crate::tr("−10 мс"),
                "region.nudge",
                json!({"ms":-10}),
            ))
            .child(op(
                "later",
                crate::tr("+10 мс"),
                "region.nudge",
                json!({"ms":10}),
            ))
            .child(op(
                "lower",
                crate::tr("−1 дБ"),
                "region.gain",
                json!({"delta_db":-1}),
            ))
            .child(
                label(
                    crate::i18n::message(
                        "{:+.1} дБ",
                        &[format_args!("{:+.1}", 20. * r.state.gain.abs().log10())],
                    ),
                    GREEN,
                )
                .px_2(),
            )
            .child(op(
                "higher",
                crate::tr("+1 дБ"),
                "region.gain",
                json!({"delta_db":1}),
            ))
            .child(btn(
                cx,
                "mute",
                crate::tr("Молча"),
                r.state.muted,
                |v, _, _| {
                    v.perform(
                        "region.mute",
                        json!({"muted":!v.session.regions[v.selected].state.muted}),
                    )
                },
            ))
            .child(op("undo", crate::tr("Отменить"), "edit.undo", json!({})))
            .child(op("redo", crate::tr("Вернуть"), "edit.redo", json!({})))
    }
    fn ruler(&self, cx: &Context<Self>, scale: Scale) -> Div {
        let mut ruler = div()
            .flex_1()
            .h_full()
            .relative()
            .bg(rgb(0x141517))
            .overflow_hidden()
            .cursor_crosshair();
        for (x, time) in scale.ticks(self.session.rate) {
            ruler = ruler.child(line(x, 0x64666a)).child(
                label(time, DIM)
                    .absolute()
                    .left(px(x + 5.))
                    .top(px(6.))
                    .text_size(px(12.)),
            );
        }
        ruler = ruler.child(line(scale.x(self.pos()), RED)).child(
            label("▼", RED)
                .absolute()
                .left(px(scale.x(self.pos()) - 6.))
                .top(px(15.)),
        );
        div()
            .flex()
            .flex_none()
            .h(px(32.))
            .child(
                div()
                    .w(px(SIDE))
                    .h_full()
                    .flex()
                    .items_center()
                    .px_3()
                    .bg(rgb(BAR))
                    .child(label(
                        crate::i18n::message(
                            "Дорожки  {}     Регионы  {}",
                            &[
                                format_args!("{}", self.session.tracks.len()),
                                format_args!("{}", self.session.regions.len()),
                            ],
                        ),
                        DIM,
                    )),
            )
            .child(ruler.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.seek(scale.time(e.position.x));
                    cx.notify()
                }),
            ))
    }
    fn lane(&self, cx: &Context<Self>, scale: Scale, track: usize, h: f32) -> Div {
        let t = &self.session.tracks[track];
        let active = t.regions.contains(&self.selected);
        let mut clips = div()
            .flex_1()
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x303133))
            .cursor_crosshair();
        for (x, _) in scale.ticks(self.session.rate) {
            clips = clips.child(line(x, 0x47494c))
        }
        let mut order = vec![];
        for i in t.regions.clone() {
            let r = &self.session.regions[i];
            let start = self.session.start(r);
            let x = scale.x(start);
            let end = scale.x(start + r.frames);
            if x >= scale.width || end <= 0. {
                continue;
            }
            let left = x.max(0.);
            let width = (end.min(scale.width) - left).max(1.);
            let selected = i == self.selected;
            let peak = self.audio.clips[i].as_ref().map(|c| c.peaks.clone());
            let offline = peak.is_none();
            let level = r.state.gain;
            let color = if r.state.muted {
                0x818386
            } else if selected {
                0xecba92
            } else if t.muted {
                0xb19997
            } else {
                tint(t.color, 0xeeeeee, 32)
            };
            let fill_color = if selected {
                0x562f2f
            } else if t.muted || r.state.muted {
                0x424042
            } else {
                tint(t.color, 0x363537, 21)
            };
            let plot = canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let Some(data) = &peak else { return };
                    let mid = f32::from(b.size.height) / 2.;
                    let step = data.len() as f32 / (end - x).max(0.001);
                    for k in 0..(f32::from(b.size.width).ceil() as usize) {
                        let off = left - x + k as f32;
                        let a = ((off * step) as usize).min(data.len());
                        let z = (((off + 1.) * step).ceil() as usize).min(data.len());
                        let (lo, hi) = data[a..z]
                            .iter()
                            .fold((0f32, 0f32), |(l, h), &(a, b)| (l.min(a), h.max(b)));
                        let top = mid * (1. - (hi * level.abs()).min(1.));
                        let bottom = mid * (1. - (lo * level.abs()).max(-1.));
                        w.paint_quad(fill(
                            Bounds::new(
                                b.origin + point(px(k as f32), px(top)),
                                size(px(1.), px((bottom - top).max(1.))),
                            ),
                            rgb(color),
                        ));
                    }
                },
            )
            .size_full();
            let name = if offline {
                crate::i18n::message("Нет PCM · {}", &[format_args!("{}", r.name)])
            } else if r.state.muted {
                format!("M · {}", r.name)
            } else {
                r.name.clone()
            };
            clips = clips.child(
                div()
                    .absolute()
                    .left(px(left))
                    .w(px(width))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(rgb(fill_color))
                    .border_1()
                    .border_color(rgb(if selected { RED } else { 0x222325 }))
                    .child(
                        label(name, if offline { AMBER } else { INK })
                            .text_size(px(12.))
                            .truncate()
                            .px_1()
                            .bg(rgb(tint(fill_color, 0x111213, 70))),
                    )
                    .child(div().flex_1().min_h_0().child(plot)),
            );
            order.push((i, start, start + r.frames));
        }
        let clips = clips.child(line(scale.x(self.pos()), RED)).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                let pos = scale.time(e.position.x);
                if let Some(&(i, start, _)) =
                    order.iter().rev().find(|(_, a, b)| *a <= pos && pos < *b)
                {
                    v.selected = i;
                    v.seek(if e.click_count == 2 { start } else { pos });
                } else {
                    v.seek(pos)
                }
                cx.notify()
            }),
        );
        let header = div()
            .w(px(SIDE))
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .flex_none()
            .px_2()
            .py_2()
            .bg(rgb(if active { 0x703d3d } else { 0x3a3b3d }))
            .border_l_4()
            .border_color(rgb(t.color))
            .child(
                label(t.name.clone(), INK)
                    .font_weight(FontWeight::MEDIUM)
                    .truncate(),
            )
            .child(
                row()
                    .child(btn(
                        cx,
                        ("solo", track),
                        "S",
                        self.solo == Some(track),
                        move |v, _, _| {
                            v.stop();
                            v.solo = if v.solo == Some(track) {
                                None
                            } else {
                                Some(track)
                            };
                            if let Some(i) = v.session.tracks[track].regions.clone().next() {
                                v.select(i)
                            }
                        },
                    ))
                    .child(label(if t.muted { " M " } else { "   " }, AMBER))
                    .child(label(
                        crate::i18n::message(
                            "{} рег. {}",
                            &[
                                format_args!("{}", t.regions.len()),
                                format_args!(
                                    "{}",
                                    if t.hidden {
                                        crate::tr("· скрыта")
                                    } else {
                                        ""
                                    }
                                ),
                            ],
                        ),
                        DIM,
                    )),
            );
        div()
            .flex()
            .flex_none()
            .w_full()
            .h(px(h))
            .border_b_1()
            .border_color(rgb(0x161719))
            .child(header)
            .child(clips)
    }
}
impl Render for Editor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tick(w);
        let size = w.viewport_size();
        let root = div()
            .track_focus(&self.focus)
            .text_size(px(13.))
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .on_key_down(cx.listener(|v, k, w, cx| {
                v.key(k);
                v.focus.focus(w, cx);
                cx.notify()
            }));
        if let Some(Recording::Preparing { .. }) = &self.recording {
            return root
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(label(
                    crate::tr("Подготовка фонограммы   ·   Микрофон выключен"),
                    INK,
                ))
                .child(btn(
                    cx,
                    "cancel-mix",
                    crate::tr("Отменить   ·   Пробел"),
                    false,
                    |v, _, _| v.take_action(),
                ));
        }
        if let Some(Recording::Active {
            stream,
            path,
            at,
            peaks,
        }) = &self.recording
        {
            return root.child(self.live_take(cx, stream, path, *at, peaks, size));
        }
        let scale = Scale {
            start: self.origin,
            len: self.span,
            width: (f32::from(size.width) - SIDE).max(1.),
        };
        let n = self
            .session
            .tracks
            .iter()
            .filter(|t| !t.hidden || self.show_hidden)
            .count()
            .max(1);
        let height = ((f32::from(size.height) - 216.) / n as f32).clamp(85., 196.);
        let mut rows = div()
            .id("tracks")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(0x222426));
        for (i, t) in self.session.tracks.iter().enumerate() {
            if self.show_hidden || !t.hidden {
                rows = rows.child(self.lane(cx, scale, i, height))
            }
        }
        let footer = row()
            .h(px(36.))
            .px_2()
            .bg(rgb(0x202123))
            .when(self.audio.missing > 0, |bar| {
                bar.child(label(
                    crate::i18n::message(
                        "Без PCM · {}   ",
                        &[format_args!("{}", self.audio.missing)],
                    ),
                    AMBER,
                ))
            })
            .child(
                label(
                    self.status.clone(),
                    if self.session.recovery { AMBER } else { INK },
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .when(self.last_copy.is_some(), |b| {
                b.child(btn(
                    cx,
                    "path",
                    if self
                        .last_copy
                        .as_ref()
                        .is_some_and(|p| p.extension().is_some_and(|v| v == "wav"))
                    {
                        crate::tr("Путь к WAV")
                    } else {
                        crate::tr("Скопировать путь")
                    },
                    false,
                    |v, _, cx| {
                        if let Some(p) = &v.last_copy {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                p.display().to_string(),
                            ))
                        }
                    },
                ))
            })
            .child(label("◢", DIM).on_mouse_down(MouseButton::Left, |_, w, _| {
                w.start_window_resize(ResizeEdge::BottomRight)
            }));
        let editor=div().flex().flex_col().size_full().child(self.title(cx)).child(self.transport(cx))
            .child(self.tools(cx)).child(self.ruler(cx,scale)).child(rows)
            .child(row().px_2().h(px(28.)).bg(rgb(BG)).child(label(crate::tr("Пробел   Пуск / пауза       ← →   Регион       ↑ ↓   Усиление       Shift + ← →   Сдвиг       M   Молча       Ctrl + S   Копия"),DIM).text_size(px(12.))))
            .child(footer);
        if self.importing.is_some() {
            root.flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    label(
                        if self.input.as_ref().is_some_and(Input::bwf) {
                            crate::tr("Сохранение WAV с меткой времени")
                        } else {
                            crate::tr("libardour   ·   Проверка новой дорожки")
                        },
                        GREEN,
                    )
                    .text_size(px(18.)),
                )
                .child(label(self.status.clone(), INK))
        } else if self.confirm {
            root.flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(label(crate::tr("Есть несохранённые правки"), INK).text_size(px(19.)))
                .child(
                    row()
                        .child(btn(
                            cx,
                            "back",
                            crate::tr("Продолжить монтаж"),
                            false,
                            |v, _, _| v.confirm = false,
                        ))
                        .child(btn(
                            cx,
                            "discard",
                            crate::tr("Закрыть без сохранения"),
                            false,
                            |_, w, _| w.remove_window(),
                        ))
                        .child(btn(
                            cx,
                            "commit",
                            crate::tr("Сохранить копию"),
                            true,
                            |v, _, _| v.save(),
                        )),
                )
        } else {
            root.child(editor)
        }
    }
}
