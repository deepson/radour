// SPDX-License-Identifier: GPL-3.0-or-later
//! MIX-06. One dock before the master. The send id is part of every edit,
//! including the release of a drag that began before a target change.
use super::*;
use daw_control::engine::CueSend;

#[derive(Default)]
pub(super) struct Panel {
    target: String,
    show: bool,
}
pub(super) fn link<'a>(r: &'a Strip, dest: &str) -> Option<&'a CueSend> {
    r.cue_sends.iter().find(|f| f.level.target == dest)
}
impl Panel {
    pub fn select(&mut self, route: &str, show: bool) {
        self.target = route.to_owned();
        self.show = show;
    }
    pub fn dock<'a>(&self, s: &'a State) -> Option<&'a Strip> {
        let mut buses = s.music.console.iter().filter(|r| r.foldback);
        buses
            .clone()
            .find(|b| b.id == self.target)
            .or_else(|| buses.next_back())
    }
    // A vanished mix must never redirect edits to another performer.
    pub fn active<'a>(&self, s: &'a State) -> Option<&'a str> {
        if !self.show {
            return None;
        }
        self.dock(s)
            .filter(|r| r.id == self.target)
            .map(|r| r.id.as_str())
    }
    pub fn status(&self, s: &State) -> Option<Value> {
        let id = &self.dock(s)?.id;
        let tracks: Vec<_> = s
            .music
            .console
            .iter()
            .filter(|r| link(r, id).is_some())
            .map(|r| &r.id)
            .collect();
        Some(json!({"id":id,"show":self.active(s).is_some(),"tracks":tracks}))
    }
}
impl Live {
    pub(super) fn fold_band(&self, cx: &Context<Self>, s: &State, r: &Strip, color: u32) -> Div {
        let buses: Vec<_> = s.music.console.iter().filter(|b| b.foldback).collect();
        let n = buses.iter().position(|b| b.id == r.id).unwrap_or_default();
        let show = self.foldback.active(s).is_some();
        let arrow = |name: &'static str, index: Option<usize>| {
            let target = index.and_then(|i| buses.get(i)).map(|b| b.id.clone());
            let enabled = target.is_some();
            tool(cx, name, name, false, move |v, _, _| {
                if let Some(id) = &target {
                    v.foldback.select(id, show);
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(18.))
            .h(px(17.))
            .px_0()
            .opacity(if enabled { 1. } else { 0.4 })
        };
        pack()
            .h(px(18.))
            .gap(px(1.))
            .child(arrow("‹", n.checked_sub(1)))
            .child(arrow("›", Some(n + 1)))
            .child(
                label(format!("{}", n + 1), INK)
                    .flex_1()
                    .text_center()
                    .h_full()
                    .rounded(px(3.))
                    .bg(shade(tint(color, 0xffffff, 83), tint(color, 0, 62))),
            )
    }
    pub(super) fn fold_button(&self, cx: &Context<Self>, s: &State, r: &Strip) -> Div {
        let on = self.foldback.active(s) == Some(&r.id);
        let id = r.id.clone();
        pack().child(
            tool(
                cx,
                "monitor-sends",
                crate::tr("Показывать посылы"),
                on,
                move |v, _, _| v.foldback.select(&id, !on),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex_1()
            .text_size(px(10.5))
            .px_0()
            .bg(if on {
                shade(0x67bed8, 0x3784a3)
            } else {
                shade(0x485d69, 0x2b414e)
            }),
        )
    }
    pub(super) fn cue_pan_strip(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        send: &CueSend,
        compact: bool,
    ) -> Div {
        let Some(pan) = send.pan else {
            return if compact {
                div()
            } else {
                field(crate::tr("Посыл"))
            };
        };
        self.send_pan_strip(cx, r, &send.id, pan, compact)
    }
    pub(super) fn send_pan_strip(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        id: &str,
        pan: f64,
        compact: bool,
    ) -> Div {
        let (pan, motion) = self.cue_motion(r, id, pan);
        let reset = json!({"op":"console.send_pan","route":r.id,"slot":id,"value":0.5});
        let (source, slot) = (r.id.clone(), id.to_owned());
        let delta = if compact { 8. } else { 13. };
        let mut knob = div()
            .flex_none()
            .size(px(delta * 2.))
            .rounded_full()
            .bg(shade(0x656567, 0x232527))
            .border_1()
            .border_color(rgb(BLACK))
            .relative()
            .child(
                div()
                    .absolute()
                    .rounded_full()
                    .size(px(3.))
                    .bg(rgb(0x88d1ff))
                    .left(px(
                        delta - 2.5 + (delta - 3.) * ((pan as f32 - 0.5) * 4.7).sin()
                    ))
                    .top(px(delta
                        - 2.5
                        - (delta - 3.) * ((pan as f32 - 0.5) * 4.7).cos())),
            );
        if !compact {
            let value = (pan * 200. - 100.).round() as i32;
            knob = pack()
                .w_full()
                .h(px(34.))
                .justify_center()
                .items_center()
                .child(knob)
                .child(
                    label(
                        if value == 0 {
                            crate::tr("Центр").into()
                        } else {
                            format!("{value:+}%")
                        },
                        0xa8dcef,
                    )
                    .text_size(px(10.)),
                );
        }
        knob.cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count == 2 || e.modifiers.control {
                        v.send(Action::Console(reset.clone()));
                    } else {
                        motion.start(v,e.position,if e.modifiers.shift{960.}else{120.});
                        v.status=crate::tr("Панорама посыла · влево и вправо, Shift точнее, двойной щелчок по центру").into();
                    }
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                cx.stop_propagation();
                if d.abs() < 0.01 {
                    return;
                }
                let step = if e.modifiers.shift { 0.005 } else { 0.05 };
                let value = (pan + f64::from(d.signum()) * step).clamp(0., 1.);
                v.send(Action::Console(
                    json!({"op":"console.send_pan","route":source,"slot":slot,"value":value}),
                ));
                cx.notify();
            }))
    }
    pub(super) fn fold_rows(&self, cx: &Context<Self>, s: &State, dest: &Strip) -> Div {
        let bus = dest.id.clone();
        let mut list = stack().p(px(1.)).gap(px(2.));
        let mut empty = true;
        for r in &s.music.console {
            let Some(send) = link(r, &bus) else {
                continue;
            };
            empty = false;
            let source = r.id.clone();
            let target = bus.clone();
            let toggle = json!({"op":"console.send_enable","route":r.id,"slot":send.id,"enabled":!send.enabled});
            let pick = r.id.clone();
            let line = pack()
                .h(px(17.))
                .items_center()
                .rounded(px(3.))
                .bg(shade(0x222934, 0x181a1d))
                .child(
                    div()
                        .cursor_pointer()
                        .p(px(2.))
                        .child(mixer::lamp(send.enabled))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.send(Action::Console(toggle.clone()));
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    label(r.name.clone(), INK)
                        .cursor_pointer()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                v.choose(&pick);
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    label(
                        if send.post {
                            crate::tr("после")
                        } else {
                            crate::tr("до")
                        },
                        0x9eaab6,
                    )
                    .flex_none()
                    .text_size(px(8.)),
                )
                .child(self.cue_pan_strip(cx, r, send, true));
            list = list.child(
                stack()
                    .flex_none()
                    .child(line)
                    .child(self.aux_meter(cx, r, &send.id, &send.level, send.enabled, true))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.fold_popup(&target, Some(&source), e.position);
                            cx.notify();
                        }),
                    ),
            );
        }
        if empty {
            list = list.child(
                label(
                    crate::tr("Выделите дорожки и нажмите здесь правой кнопкой"),
                    MUTED,
                )
                .whitespace_normal()
                .p(px(4.))
                .text_center()
                .text_size(px(10.)),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .bg(rgb(BLACK))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.fold_popup(&bus, None, e.position);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("foldback-sends")
                    .size_full()
                    .overflow_y_scroll()
                    .child(list),
            )
    }
}
