// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-01. Track selection is captured when the dialog opens.
use super::*;

pub(super) const POSITIONS: [(&str, &str); 4] = [
    ("first", "В начало"),
    ("before", "Перед выделением"),
    ("after", "После выделения"),
    ("last", "В конец"),
];
pub(super) struct Dialog {
    ids: Vec<String>,
    tracks: bool,
    count: u8,
    copy: bool,
    at: usize,
    center: Option<Point<Pixels>>,
    replace: bool,
    open: Option<usize>,
}
impl Dialog {
    fn max(&self) -> u8 {
        (16 / self.ids.len()) as u8
    }
    fn step(&mut self, delta: i8) {
        self.count = (self.count as i8 + delta).clamp(1, self.max() as i8) as u8;
        self.replace = true;
    }
    pub(super) fn status(&self) -> Value {
        json!({"tracks":self.ids,"count":self.count,"playlist":if self.copy{"copy"}else{"new"},"at":POSITIONS[self.at].0})
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>) -> Div {
        let (w, h) = v.dimensions;
        let center = self.center.unwrap_or(point(px(w / 2.), px(h / 2.))) + v.modal_shift;
        let x = (f32::from(center.x) - 181.).clamp(0., (w - 362.).max(0.));
        let y = (f32::from(center.y) - 98.).clamp(28., (h - 200.).max(28.));
        let count_button = |id: &'static str, caption: &'static str, delta: i8| {
            tool(cx, id, caption, false, move |v, _, _| {
                if let Some(d) = v.duplicate.as_mut() {
                    d.step(delta);
                }
            })
            .w(px(21.))
            .px_0()
        };
        let radio = |copy, caption: &'static str| {
            let active = self.copy == copy;
            pack()
                .h(px(22.))
                .w_full()
                .cursor_pointer()
                .hover(|b| b.bg(dialog_style::hover(0x505050)))
                .child(
                    label(
                        if active { "◉" } else { "○" },
                        if active { INK } else { MUTED },
                    )
                    .w(px(14.)),
                )
                .child(label(caption, INK))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        if let Some(d) = v.duplicate.as_mut() {
                            d.copy = copy;
                            d.open = None;
                        }
                        cx.notify()
                    }),
                )
        };
        let dialog = stack()
            .when(v.cinema(), |b| {
                b.child(v.dialog_title(
                    cx,
                    crate::tr("Дублировать дорожки и шины"),
                    |v| v.duplicate = None,
                ))
            })
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(362.))
            .h(px(196.))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .bg(dialog_style::raised(BAR))
            .p(px(9.))
            .gap(px(3.))
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                pack()
                    .child(label(crate::tr("Сколько копий каждой дорожки/шины"), INK).flex_1())
                    .child(count_button("dup-minus", "−", -1))
                    .child(
                        field(self.count.to_string())
                            .w(px(30.))
                            .justify_center()
                            .bg(if self.replace {
                                dialog_style::selected(0x225673)
                            } else {
                                dialog_style::entry(BLACK)
                            }),
                    )
                    .child(count_button("dup-plus", "+", 1)),
            )
            .child(
                label(
                    crate::i18n::message(
                        "Выбрано  ·  {}     Всего копий  ·  {}",
                        &[
                            format_args!("{}", self.ids.len()),
                            format_args!("{}", self.count as usize * self.ids.len()),
                        ],
                    ),
                    MUTED,
                )
                .h(px(18.)),
            )
            .child(stack().h(px(45.)).flex_none().when(self.tracks, |b| {
                b.child(radio(true, crate::tr("Скопировать плейлист")))
                    .child(radio(false, crate::tr("Создать новый плейлист")))
            }))
            .child(
                pack()
                    .child(label(crate::tr("Вставить копии"), INK).flex_1())
                    .child(
                        tool(
                            cx,
                            "dup-placement",
                            format!("{}   ▾", crate::tr(POSITIONS[self.at].1)),
                            false,
                            |v, _, _| {
                                if let Some(d) = v.duplicate.as_mut() {
                                    d.open = Some(d.at);
                                }
                            },
                        )
                        .w(px(186.)),
                    ),
            )
            .child(
                label(
                    crate::tr("Внешние входы и выходы подключаются вручную"),
                    MUTED,
                )
                .text_size(px(11.))
                .h(px(18.)),
            )
            .child(div().flex_1())
            .child(
                pack()
                    .child(div().flex_1())
                    .child(
                        tool(
                            cx,
                            "dup-cancel",
                            crate::tr("Отмена"),
                            false,
                            |v, _, _| v.duplicate = None,
                        )
                        .w(px(81.)),
                    )
                    .child(
                        tool(cx, "dup-ok", crate::tr("ОК"), true, |v, _, _| {
                            v.submit_duplicate()
                        })
                        .w(px(60.)),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(dialog_style::scrim(0))
            .child(dialog)
            .when_some(self.open, |b, selected| {
                let mut options = stack()
                    .absolute()
                    .left(px(x + 166.))
                    .top(px(y + 128.))
                    .w(px(186.))
                    .occlude()
                    .bg(dialog_style::raised(BAR))
                    .border_1()
                    .border_color(dialog_style::edge(BLACK))
                    .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
                    .shadow_lg();
                for (i, (_, text)) in POSITIONS.iter().enumerate() {
                    options = options.child(
                        div()
                            .id(("dup-position", i))
                            .w_full()
                            .h(px(21.))
                            .pl_1()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(rgb(surface(INK)))
                            .when(selected == i, |b| b.bg(dialog_style::selected(0x365b6b)))
                            .hover(|b| b.bg(dialog_style::hover(0x40758e)))
                            .child(crate::tr(text))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(d) = v.duplicate.as_mut() {
                                        d.at = i;
                                        d.open = None;
                                    }
                                    cx.notify()
                                }),
                            ),
                    )
                }
                b.child(options)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    cx.stop_propagation();
                    if v.duplicate.as_mut().is_none_or(|d| d.open.take().is_none()) {
                        v.duplicate = None;
                    }
                    cx.notify()
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }
}
impl Live {
    pub(super) fn open_duplicate(&mut self, at: Option<(&str, Point<Pixels>)>) {
        let Some(s) = self.state.as_ref() else { return };
        if self.arming || self.waiting || s.punch.is_some() || !s.snap.session.transport.stopped {
            self.status = crate::tr("Остановите транспорт перед дублированием").into();
            return;
        }
        let mut ids = self.marked_lanes();
        if let Some((id, _)) = at
            && !ids.iter().any(|k| k == id)
        {
            ids = vec![id.to_owned()];
        }
        ids.retain(|id| s.music.console.iter().any(|r| &r.id == id && !r.master));
        if ids.is_empty() || ids.len() > 16 {
            self.status = crate::tr("Выберите до 16 дорожек или шин").into();
            return;
        }
        let tracks = s
            .music
            .console
            .iter()
            .any(|r| ids.contains(&r.id) && !r.bus);
        self.menu = None;
        self.floating = None;
        self.reset_modal();
        self.duplicate = Some(Dialog {
            ids,
            tracks,
            count: 1,
            copy: tracks,
            at: 3,
            center: at.map(|p| p.1),
            replace: true,
            open: None,
        })
    }
    fn submit_duplicate(&mut self) {
        if self.waiting || self.failed || self.offline {
            return;
        }
        let Some(d) = self.duplicate.take() else {
            return;
        };
        let mut cmd = d.status();
        cmd["op"] = json!("console.duplicate");
        self.send(Action::Console(cmd));
    }
    pub(super) fn duplicate_key(&mut self, k: &Keystroke) -> bool {
        let Some(d) = self.duplicate.as_mut() else {
            return false;
        };
        if let Some(i) = d.open {
            match k.key.as_str() {
                "escape" => d.open = None,
                "enter" | "return" => {
                    d.at = i;
                    d.open = None;
                }
                "up" => d.open = Some(i.saturating_sub(1)),
                "down" => d.open = Some((i + 1).min(3)),
                "home" => d.open = Some(0),
                "end" => d.open = Some(3),
                _ => {}
            }
            return true;
        }
        match k.key.as_str() {
            "escape" => self.duplicate = None,
            "enter" | "return" => self.submit_duplicate(),
            "up" => d.step(1),
            "down" => d.step(-1),
            "space" if d.tracks => d.copy = !d.copy,
            "tab" => d.open = Some(d.at),
            "backspace" | "delete" => {
                d.count = 1;
                d.replace = true;
            }
            key => {
                if let Ok(n @ 0..=9) = key.parse::<u8>() {
                    let next = if d.replace { n } else { d.count * 10 + n };
                    d.count = next.clamp(1, d.max());
                    d.replace = false;
                }
            }
        }
        true
    }
}
