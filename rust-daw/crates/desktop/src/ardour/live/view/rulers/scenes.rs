// SPDX-License-Identifier: GPL-3.0-or-later
//! MIX-08. Mixer memory is distinct from MIDI and audio cue rows.
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/mixer_ui.cc#L4415-L4472
use super::*;

impl Live {
    pub(in super::super) fn stored_mix(&self, n: u8) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.music.mixes.iter().any(|m| m.slot == n && m.stored))
    }
    pub(in super::super) fn mix_name(&mut self, n: u8, rename: bool, at: Point<Pixels>) {
        let name = self
            .state
            .as_ref()
            .and_then(|s| s.music.mixes.iter().find(|m| m.slot == n && m.stored))
            .map_or_else(
                || crate::i18n::message("Сцена {n}", &[format_args!("{n}")]),
                |m| m.name.clone(),
            );
        self.float_at(Popup::MixName(n, rename), at, name);
    }
    pub(in super::super) fn recall_mix(&mut self, n: u8, selected: bool) {
        let routes = if selected {
            self.marked_lanes()
        } else {
            vec![]
        };
        if selected && (routes.is_empty() || routes.iter().any(String::is_empty)) {
            self.status = crate::tr("Выберите каналы микшера").into();
            return;
        }
        self.send(Action::Console(
            json!({"op":"console.mix_recall","slot":n,"routes":routes}),
        ));
    }
    pub(in super::super) fn mixer_memory(
        &self,
        cx: &Context<Live>,
        s: &State,
        compact: bool,
    ) -> Div {
        let mut frame = stack()
            .flex_none()
            .bg(rgb(if self.cinema() {
                self.colors().raised
            } else {
                BAR
            }))
            .px(px(4.))
            .pb(px(3.))
            .child(
                label(
                    crate::tr("  Сцены микшера (загрузка по F1..F8)"),
                    if self.cinema() {
                        self.colors().text
                    } else {
                        INK
                    },
                )
                .text_size(px(10.))
                .h(px(20.))
                .pt(px(3.))
                .truncate(),
            );
        let mut rows = stack().gap(px(2.)).min_h_0();
        let mut line = pack();
        for m in &s.music.mixes {
            let n = m.slot;
            let stored = m.stored;
            let name = if stored {
                m.name.clone()
            } else if n == 1 {
                crate::tr("(Щёлкните ПКМ для сохранения)").to_owned()
            } else {
                String::new()
            };
            let b = pack()
                .h(px(20.))
                .flex_none()
                .cursor_pointer()
                .child(
                    field(n.to_string())
                        .w(px(18.))
                        .h(px(20.))
                        .flex_none()
                        .when(m.last, |d| d.border_color(rgb(GREEN))),
                )
                .when(!compact, |d| {
                    d.child(
                        label(
                            name,
                            if self.cinema() {
                                self.colors().sub
                            } else if stored {
                                INK
                            } else {
                                MUTED
                            },
                        )
                        .text_size(px(11.))
                        .flex_1()
                        .truncate()
                        .when(!stored, |d| d.italic())
                        .when(m.last, |d| d.font_weight(FontWeight::BOLD)),
                    )
                })
                .hover(|d| {
                    d.bg(rgb(if self.cinema() {
                        self.colors().hot()
                    } else {
                        0x515254
                    }))
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        v.float_at(Popup::MixMenu(n), e.position, String::new());
                        cx.notify()
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if !stored {
                            v.mix_name(n, false, e.position);
                        } else if e.modifiers.shift {
                            v.recall_mix(n, true);
                        } else {
                            v.recall_mix(n, false);
                        }
                        cx.notify()
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |v, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if stored && v.gesture.is_none() {
                            v.audition(
                                Action::Console(
                                    json!({"op":"console.mix_recall","slot":n,"routes":[]}),
                                ),
                                false,
                            );
                            if v.adjusting.is_some() {
                                v.gesture = Some(Gesture::MixScene);
                            }
                            cx.notify()
                        }
                    }),
                );
            if compact {
                line = line.child(b);
                if n % 4 == 0 {
                    rows = rows.child(line);
                    line = pack();
                }
            } else {
                rows = rows.child(b);
            }
        }
        frame = frame.child(rows);
        frame
    }
}
