// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-10. This view changes the region window, never the source events.
use super::*;
use daw_control::engine::MidiSource;

#[derive(Clone, serde::Serialize)]
pub(super) struct Editor {
    clip: String,
    revision: u64,
    draft: [i64; 2],
    edge: usize,
    base: i64,
    step: i64,
    pending: bool,
}
impl Editor {
    fn new(c: &Clip, revision: u64, step: i64) -> Self {
        Self {
            clip: c.id.clone(),
            revision,
            draft: [c.offset, c.offset + c.length],
            edge: 0,
            base: (c.offset - 2 * step).max(0) / (step * 8) * (step * 8),
            step,
            pending: false,
        }
    }
    fn check(&self, s: &State) -> Option<Arc<MidiSource>> {
        let (rev, src) = s.midi_source.as_ref()?;
        (*rev == self.revision && s.snap.version.revision == *rev && self.clip == src.clip)
            .then(|| src.clone())
    }
    fn place(&mut self, allowed: [i64; 2], tick: i64) {
        let mut range = allowed;
        if self.edge == 0 {
            range[1] = range[1].min(self.draft[1] - 1)
        } else {
            range[0] = range[0].max(self.draft[0] + 1)
        }
        if range[1] >= range[0] {
            self.draft[self.edge] = tick.clamp(range[0], range[1]);
        }
    }
    fn focus(&mut self, edge: usize) {
        self.edge = edge;
        let pos = self.draft[edge];
        if !(self.base..=self.base + self.step * 16).contains(&pos) {
            self.base = (pos - self.step * 8).max(0) / self.step * self.step;
        }
    }
    fn adjust(&mut self, src: &MidiSource, cmd: &str, fine: bool) {
        let span = self.step * 16;
        let skip = if fine { 1 } else { self.step };
        match cmd {
            "left" | "right" => {
                let d = if cmd == "left" { -skip } else { skip };
                self.place(src.allowed, self.draft[self.edge] + d);
                self.focus(self.edge);
            }
            "tab" => self.focus(1 - self.edge),
            "first" => self.focus(0),
            "last" => self.focus(1),
            "home" => self.base = 0,
            "end" => self.base = (src.duration - 1).max(0) / span * span,
            "pageup" => self.base = (self.base - span).max(0),
            "pagedown" => {
                if self.base + span < src.duration {
                    self.base += span;
                }
            }
            "grid" => {
                self.step = match self.step {
                    60 => 1920,
                    _ => self.step / 2,
                };
                self.base = self.base / self.step * self.step;
                self.focus(self.edge);
            }
            "all" if src.allowed[1] > src.allowed[0] => {
                self.draft = src.allowed;
                self.focus(0);
            }
            "reset" => {
                self.draft = src.bounds;
                self.focus(0);
            }
            _ => (),
        }
    }
}
impl Roll {
    // Keep an unacknowledged draft intact on rejection or concurrent Undo.
    pub(super) fn after_crop(&mut self, s: &State) {
        let Some(e) = &mut self.source else { return };
        if !e.pending || s.snap.version.revision == e.revision {
            return;
        }
        e.pending = false;
        if let Some((i, _)) = s
            .music
            .clips
            .iter()
            .enumerate()
            .find(|(_, c)| c.id == e.clip && [c.offset, c.offset + c.length] == e.draft)
        {
            self.clip = i;
            self.source = None;
            self.page = 0;
            self.set_notes(&[]);
        }
    }
    pub(super) fn cancel_crop(&mut self) {
        if let Some(e) = &mut self.source {
            e.pending = false;
        }
    }
}

impl Live {
    pub(super) fn source_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        btn(
            cx,
            "piano-source",
            crate::tr("Источник"),
            false,
            |v, _, _| v.open_source(),
        )
    }
    fn open_source(&mut self) {
        if self.waiting || self.closing {
            return;
        }
        if self.roll.entry.is_some() {
            self.status = crate::tr("Сначала завершите пошаговый ввод").into();
            return;
        }
        let Some(s) = self.state.as_deref() else {
            return;
        };
        if s.snap.session.transport.rolling || s.snap.session.transport.record_enabled {
            self.status = crate::tr("Для просмотра исходных нот остановите транспорт").into();
            return;
        }
        let Some(c) = self.roll.clip(s) else { return };
        if let Some(editor) = &self.roll.source
            && editor.clip != c.id
        {
            self.roll.source = None;
            self.status = crate::tr("Регион изменился. Выберите его заново").into();
            return;
        }
        let id = c.id.clone();
        self.roll.source = Some(Editor::new(c, s.snap.version.revision, self.roll.step));
        self.roll.tuning = None;
        self.roll.seq.open = false;
        self.send(Action::MidiSource(id));
    }
    fn source_command(&mut self, cmd: &str, fine: bool) {
        match cmd {
            "escape" => {
                self.roll.source = None;
                return;
            }
            "refresh" => {
                self.open_source();
                return;
            }
            _ => (),
        }
        let Some(editor) = &mut self.roll.source else {
            return;
        };
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(src) = editor.check(s) else {
            self.status = crate::tr("Обновите просмотр источника").into();
            return;
        };
        if editor.pending {
            return;
        }
        if cmd != "enter" {
            editor.adjust(&src, cmd, fine);
            return;
        }
        if self.waiting || self.closing || editor.draft == src.bounds {
            return;
        }
        if s.snap.session.transport.rolling || s.snap.session.transport.record_enabled {
            self.status = crate::tr("Остановите транспорт перед изменением границ").into();
            return;
        }
        if !s
            .music
            .clips
            .iter()
            .any(|c| c.id == src.clip && c.source == src.source && !c.locked && !c.position_locked)
        {
            self.status = crate::tr("Регион защищён или изменился").into();
            return;
        }
        let edit = json!({"op":"music.crop","clip":src.clip,"source":src.source,
                        "start":src.start,"before":src.bounds,"after":editor.draft});
        editor.pending = true;
        self.send(Action::Music(edit));
    }
    pub(super) fn source_key(&mut self, k: &Keystroke) -> bool {
        if matches!(k.key.as_str(), "delete" | "backspace")
            || (k.modifiers.control || k.modifiers.platform)
                && matches!(k.key.as_str(), "x" | "v" | "ч" | "м")
        {
            return true;
        }
        if k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            return false;
        }
        match k.key.as_str() {
            "enter" | "escape" | "tab" | "left" | "right" | "home" | "end" | "pageup"
            | "pagedown" => {
                self.source_command(&k.key, k.modifiers.shift);
                true
            }
            _ => false,
        }
    }
    pub(super) fn source_view(
        &self,
        cx: &Context<Self>,
        s: &State,
        w: &Window,
        editor: &Editor,
    ) -> Div {
        let button = |cmd: &'static str, title: &str, on: bool| {
            btn(cx, cmd, title.to_string(), on, move |v, _, _| {
                v.source_command(cmd, false)
            })
        };
        let mut top = row()
            .h(px(40.))
            .bg(rgb(BAR))
            .px_2()
            .child(button("escape", crate::tr("‹ К нотам"), false))
            .child(label(crate::tr("Источник MIDI"), CYAN))
            .child(button("refresh", crate::tr("Обновить"), false));
        let Some(src) = editor.check(s) else {
            let text = if self.waiting {
                crate::tr("Читаю исходные события…")
            } else if s.snap.version.revision != editor.revision {
                crate::tr("Сессия изменилась. Обновите просмотр перед изменением границ.")
            } else {
                crate::tr(
                    "Не удалось прочитать источник. Проверьте готовность к записи и версию движка.",
                )
            };
            return stack().flex_1().child(top).child(label(text, GOLD).p_3());
        };
        let [lo, hi] = editor.draft;
        let [a, b] = src.bounds;
        let [start, end] = src.allowed;
        let changed = src.bounds != editor.draft;
        top = top
            .child(label(
                crate::i18n::message(
                    "В регионе    {a}–{b}",
                    &[format_args!("{a}"), format_args!("{b}")],
                ),
                MUTED,
            ))
            .child(div().flex_1())
            .child(button(
                "first",
                &crate::i18n::message("Начало  {lo}", &[format_args!("{lo}")]),
                editor.edge == 0,
            ))
            .child(button(
                "last",
                &crate::i18n::message("Конец  {hi}", &[format_args!("{hi}")]),
                editor.edge == 1,
            ))
            .child(button("all", crate::tr("Раскрыть"), false))
            .child(button("reset", crate::tr("Сбросить"), false))
            .child(button("enter", crate::tr("Применить"), changed));
        let bar = row()
            .h(px(38.))
            .bg(rgb(0x282d31))
            .px_2()
            .child(label(
                crate::i18n::message(
                    "№ {}   ·   {} нот   ·   {} событий",
                    &[
                        format_args!("{}", src.source),
                        format_args!("{}", src.notes.len()),
                        format_args!("{}", src.events.len()),
                    ],
                ),
                INK,
            ))
            .child(label(
                crate::i18n::message(
                    "   Доступно   {start}–{end}",
                    &[format_args!("{start}"), format_args!("{end}")],
                ),
                MUTED,
            ))
            .child(div().flex_1())
            .child(button("home", "|‹", false))
            .child(button("pageup", "‹", false))
            .child(button(
                "grid",
                &crate::i18n::message("Сетка 1/{}", &[format_args!("{}", 7680 / editor.step)]),
                false,
            ))
            .child(button("pagedown", "›", false))
            .child(button("end", "›|", false));
        let mut ruler = row()
            .h(px(26.))
            .gap_0()
            .bg(rgb(0x191c20))
            .child(label(crate::tr("  Тики"), MUTED).w(px(100.)));
        let col = (f32::from(w.viewport_size().width) - 100.) / 16.;
        for i in 0..16 {
            let tick = editor.base + i * editor.step;
            ruler = ruler.child(
                label(
                    tick.to_string(),
                    if tick < lo || tick >= hi { MUTED } else { INK },
                )
                .w(px(col))
                .text_size(px(11.))
                .pl_1()
                .truncate(),
            );
        }
        let min = src.notes.iter().map(|n| n[1]).min().unwrap_or(48);
        let max = src.notes.iter().map(|n| n[1]).max().unwrap_or(72);
        let bottom = (min - 2).clamp(0, 103);
        let high = (max + 2).clamp(bottom + 24, 127);
        let mut keys = stack().h_full().bg(rgb(0x262b30)).w(px(100.));
        for n in (bottom..=high).rev() {
            let black = matches!(n % 12, 1 | 3 | 6 | 8 | 10);
            let name = if high - bottom <= 36 || n % 12 == 0 {
                name(n)
            } else {
                String::new()
            };
            keys = keys.child(
                label(format!("   {name}"), if black { MUTED } else { INK })
                    .text_size(px(11.))
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(rgb(if black { 0x22262a } else { 0x353a3f })),
            );
        }
        let mut marks = stack().w(px(100.)).h_full().bg(rgb(BAR));
        for label_text in [
            "CC",
            crate::tr("Бендер"),
            crate::tr("Давление"),
            crate::tr("Программа"),
            "SysEx",
        ] {
            marks = marks.child(
                label(format!("   {label_text}"), MUTED)
                    .text_size(px(12.))
                    .flex_1(),
            );
        }
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(keys)
            .child(self.source_rows(cx, src.clone(), editor, Some((bottom, high))));
        let events = div()
            .flex()
            .h(px(110.))
            .flex_none()
            .child(marks)
            .child(self.source_rows(cx, src, editor, None));
        stack().flex_1().child(top).child(bar).child(ruler).child(body).child(events)
            .child(row().h(px(27.)).bg(rgb(0x282d31)).px_2()
                .child(label(crate::tr("Щелчок · выбранный край     ПКМ · конец     Tab · сменить край     ← → · шаг     Shift · по тику"),INK).text_size(px(12.))))
            .child(row().h(px(26.)).bg(rgb(0x1e2226)).px_2()
                .child(label(crate::tr("Серые события за границами сохраняются. Меняются только границы этого региона."),GOLD).text_size(px(12.))))
    }

    fn source_rows(
        &self,
        cx: &Context<Self>,
        src: Arc<MidiSource>,
        editor: &Editor,
        range: Option<(i64, i64)>,
    ) -> Div {
        let geo = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
        let target = geo.clone();
        let data = editor.clone();
        let mut area = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .cursor_crosshair();
        for button in [MouseButton::Left, MouseButton::Right] {
            let bounds = geo.clone();
            area = area.on_mouse_down(
                button,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    let Some(editor) = v.roll.source.as_mut() else {
                        return;
                    };
                    let Some(src) = v.state.as_deref().and_then(|s| editor.check(s)) else {
                        return;
                    };
                    if editor.pending {
                        return;
                    }
                    if button == MouseButton::Right {
                        editor.edge = 1;
                    }
                    let b = bounds.get();
                    let frac = f32::from(e.position.x - b.left()) / f32::from(b.size.width).max(1.);
                    let pos = frac * (editor.step * 16) as f32;
                    let unit = if e.modifiers.shift { 1 } else { editor.step };
                    editor.place(
                        src.allowed,
                        editor.base + (pos / unit as f32).round() as i64 * unit,
                    );
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        }
        area.child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    target.set(b);
                    let width = f32::from(b.size.width);
                    let height = f32::from(b.size.height);
                    let step = width / 16.;
                    let x = |t: i64| (t - data.base) as f32 * step / data.step as f32;
                    let mut rect = |left: f32, top: f32, right: f32, bottom: f32, color: u32| {
                        let l = left.max(0.);
                        let r = right.min(width);
                        if r > l && bottom > top {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(b.left() + px(l), b.top() + px(top)),
                                    size(px(r - l), px(bottom - top)),
                                ),
                                rgb(color),
                            ));
                        }
                    };
                    let [lo, hi] = data.draft;
                    rect(0., 0., width, height, 0x1f2226);
                    rect(x(lo), 0., x(hi), height, 0x33404a);
                    for i in 0..16 {
                        let p = i as f32 * step;
                        rect(
                            p,
                            0.,
                            p + 1.,
                            height,
                            if i % 4 == 0 { 0x586270 } else { 0x40464b },
                        );
                    }
                    if let Some((bottom, high)) = range {
                        let row = height / (high + 1 - bottom) as f32;
                        for i in bottom..=high {
                            let y = (high - i) as f32 * row;
                            rect(0., y, width, y + 1., 0x22282d);
                        }
                        for n in &src.notes {
                            let l = x(n[0]);
                            let r = x(n[0] + n[2]).max(l + 2.);
                            if r <= 0. || l >= width {
                                continue;
                            }
                            let y = (high - n[1]) as f32 * row;
                            rect(l, y + 1., r, y + (row - 1.).max(2.), 0x646e76);
                            rect(
                                l.max(x(lo)),
                                y + 1.,
                                r.min(x(hi)),
                                y + (row - 1.).max(2.),
                                CYAN,
                            );
                        }
                    } else {
                        let row = height / 5.;
                        for i in 0..5 {
                            let y = i as f32 * row;
                            rect(0., y, width, y + 1., 0x202426);
                        }
                        for (tick, kind, _, _, _) in &src.events {
                            let y = row
                                * match kind.as_str() {
                                    "cc" => 0.,
                                    "pitch" => 1.,
                                    "pressure" | "poly" => 2.,
                                    "program" => 3.,
                                    _ => 4.,
                                };
                            let p = x(*tick);
                            rect(
                                p,
                                y + 3.,
                                p + 3.,
                                y + row - 3.,
                                if (lo..hi).contains(tick) {
                                    GOLD
                                } else {
                                    0x747c86
                                },
                            );
                        }
                    }
                    for (i, &tick) in data.draft.iter().enumerate() {
                        let p = x(tick);
                        rect(
                            p - 1.,
                            0.,
                            p + 1.,
                            height,
                            if i == data.edge { GOLD } else { GREEN },
                        );
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Editor;
    #[test]
    fn edges_stay_ordered_inside_the_session_and_allow_single_ticks() {
        let mut e = Editor {
            clip: "8".into(),
            revision: 1,
            pending: false,
            draft: [1440, 2400],
            edge: 0,
            base: 0,
            step: 480,
        };
        e.place([720, 7200], 0);
        assert_eq!(e.draft, [720, 2400]);
        e.place([720, 7200], 9600);
        assert_eq!(e.draft, [2399, 2400]);
        e.focus(1);
        e.place([720, 7200], 0);
        assert_eq!(e.draft, [2399, 2400]);
        e.place([720, 7200], 9000);
        assert_eq!(e.draft, [2399, 7200]);
    }
}
