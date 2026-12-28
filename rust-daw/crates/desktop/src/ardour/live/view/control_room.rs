// SPDX-License-Identifier: GPL-3.0-or-later
//! Monitor after the master, separate from the independent foldback mixes.
//! Layout and behaviour follow gtk2_ardour/monitor_section.cc in this fork.
use super::*;
use daw_control::engine::ControlRoom;

#[derive(Clone, Copy, PartialEq)]
enum Dial {
    Volume,
    Boost,
    Dim,
    Background,
}
impl Dial {
    fn key(self) -> &'static str {
        match self {
            Self::Volume => "gain",
            Self::Dim => "attenuation",
            Self::Boost => "boost",
            Self::Background => "background",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Volume => crate::tr("Монитор"),
            Self::Dim => crate::tr("Тише"),
            Self::Boost => crate::tr("Усиление соло"),
            Self::Background => crate::tr("SiP Обр."),
        }
    }
    fn range(self, room: &ControlRoom) -> (f64, f64) {
        match self {
            Self::Volume => (-80., 20. * room.max.log10()),
            Self::Dim => (-20., 0.),
            Self::Boost => (0., 10.),
            Self::Background => (-80., 0.),
        }
    }
    fn value(self, room: &ControlRoom) -> f64 {
        match self {
            Self::Volume => room.gain,
            Self::Dim => room.attenuation,
            Self::Boost => room.boost,
            Self::Background => room.background,
        }
    }
    fn default_gain(self) -> f64 {
        match self {
            Self::Dim => 10f64.powf(-0.6),
            Self::Background => 0.,
            _ => 1.,
        }
    }
    fn command(self, value: f64) -> Action {
        Action::Console(json!({"op":"console.room_level","control":self.key(),"value":value}))
    }
}
pub(super) struct Knob {
    dial: Dial,
    start: Pixels,
    revision: u64,
    range: (f64, f64),
    db: f64,
    current: f64,
    fine: bool,
    moved: bool,
}
fn gain(db: f64, range: (f64, f64)) -> f64 {
    if db <= -80. && range.0 <= -80. {
        0.
    } else {
        10f64.powf(db.clamp(range.0, range.1) / 20.)
    }
}
fn caption(value: f64) -> String {
    if value <= 0. {
        crate::tr("−∞ дБ").into()
    } else {
        crate::i18n::message("{:.1} дБ", &[format_args!("{:.1}", 20. * value.log10())])
            .replace('.', ",")
    }
}
impl Knob {
    pub(super) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        if !v.check_mixer_revision(Some(self.revision)) {
            return;
        }
        let dy = f64::from(f32::from(self.start - at.y));
        if !self.moved && dy.abs() < 1. {
            return;
        }
        self.moved = true;
        let step = if self.fine {
            0.02
        } else if self.range.0 < -20. {
            0.38
        } else {
            0.125
        };
        self.current = gain(self.db + dy * step, self.range);
        v.status = format!("{} · {}", self.dial.title(), caption(self.current));
        v.audition(self.dial.command(self.current), finish);
    }
}
pub(super) fn dial_face(size: f32, position: f32) -> Div {
    let radius = size * 0.5;
    div()
        .size(px(size))
        .rounded_full()
        .bg(shade(0x646464, 0x353535))
        .border_1()
        .border_color(rgb(0x222222))
        .child(
            canvas(
                |_, _, _| (),
                move |b, _, win, _| {
                    let p = |t: f32, r: f32| {
                        let a = (t - 0.5) * std::f32::consts::PI * 1.52;
                        b.center() + point(px(a.sin() * r), px(-a.cos() * r))
                    };
                    for (extent, color) in [(1., 0x252525), (position, 0x7da1c7)] {
                        let mut path = PathBuilder::stroke(px(radius * 0.13));
                        path.move_to(p(0., radius * 0.89));
                        for i in 1..=42 {
                            path.line_to(p(i as f32 / 42. * extent, radius * 0.89));
                        }
                        if let Ok(path) = path.build() {
                            win.paint_path(path, rgb(color))
                        }
                    }
                    let mut path = PathBuilder::stroke(px(1.45));
                    path.move_to(p(position, radius * 0.36));
                    path.line_to(p(position, radius * 0.78));
                    if let Ok(path) = path.build() {
                        win.paint_path(path, rgb(0xfafafa))
                    }
                },
            )
            .size_full(),
        )
}
impl Live {
    pub(super) fn room_shortcut(
        &mut self,
        k: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &k.keystroke;
        if !key.modifiers.control
            || !key.modifiers.alt
            || key.modifiers.shift
            || !matches!(key.key.as_str(), "m" | "ь")
            || self.gesture.is_some()
            || self.floating.is_some()
            || self.inspector.is_some()
        {
            return false;
        }
        if !k.is_held {
            self.run_shortcut(0, 18, w, cx);
        }
        true
    }
    pub(super) fn room_switch(&mut self, key: &str, ch: usize, on: bool) {
        self.send(Action::Console(
            json!({"op":"console.room_switch","control":key,"channel":ch,"enabled":on}),
        ))
    }
    fn room_dial(&self, cx: &Context<Self>, room: &ControlRoom, dial: Dial, size: f32) -> Div {
        let revision = self.state.as_ref().unwrap().snap.version.revision;
        let range = dial.range(room);
        let value = match self.gesture.as_ref() {
            Some(Gesture::Room(k)) if k.dial == dial => k.current,
            _ => dial.value(room),
        };
        let db = (20. * value.log10()).clamp(range.0, range.1);
        let position = ((db - range.0) / (range.1 - range.0)) as f32;
        let enabled = dial != Dial::Volume || room.writable;
        let panel = stack()
            .items_center()
            .flex_1()
            .gap(px(3.))
            .child(
                label(dial.title(), INK)
                    .whitespace_nowrap()
                    .text_size(px(10.5))
                    .line_height(px(14.)),
            )
            .child(dial_face(size, position))
            .child(
                field(caption(value))
                    .w(px(70.))
                    .text_size(px(11.))
                    .justify_center()
                    .text_center(),
            );
        if !enabled {
            return panel.opacity(0.55);
        }
        panel
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !v.check_mixer_revision(Some(revision)) {
                        return;
                    }
                    if e.click_count == 2 || e.modifiers.shift {
                        v.send(dial.command(dial.default_gain()));
                    } else {
                        v.gesture = Some(Gesture::Room(Knob {
                            dial,
                            start: e.position.y,
                            revision,
                            range,
                            db,
                            current: value,
                            fine: e.modifiers.control,
                            moved: false,
                        }));
                    }
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let y = f32::from(e.delta.pixel_delta(px(28.)).y);
                if y == 0. || !v.check_mixer_revision(Some(revision)) {
                    return;
                }
                let delta = if e.modifiers.control { 0.1 } else { 1. };
                v.send(dial.command(gain(db + delta * f64::from(y.signum()), range)));
                cx.notify()
            }))
    }
    pub(super) fn room_strip(
        &self,
        cx: &Context<Self>,
        s: &State,
        room: &ControlRoom,
        h: f32,
    ) -> Div {
        let compact = h < 590.;
        let knob = if compact { 23. } else { 34. };
        let toggle = |key: &'static str, ch: usize, on: bool, title: &'static str| {
            let colors = match key {
                "cut" => (0xe4c744, 0xd29719),
                "dim" => (0x976508, 0xe29d21),
                "solo" => (0x34793a, 0x68d16f),
                _ => (0x222557, 0x4149e2),
            };
            tool(cx, (key, ch + 510), title, on, move |v, _, _| {
                v.room_switch(key, ch, !on)
            })
            .flex_1()
            .px(px(0.))
            .h(px(20.))
            .when(on, |b| b.bg(shade(colors.0, colors.1)))
            .when(on && matches!(key, "cut" | "dim"), |b| {
                b.text_color(rgb(BLACK))
            })
        };
        let playing_solo = s.music.console.iter().any(|r| r.solo);
        let isolated = s.music.console.iter().any(|r| r.isolate);
        let lamp = |text: &str, on: bool| {
            field(text.to_owned())
                .flex_1()
                .text_size(px(10.))
                .when(on, |d| d.bg(shade(0x398342, 0x2d6838)))
        };
        let mut mode = stack().gap(px(2.)).w(px(59.)).flex_none();
        for (i, key) in ["sip", "pfl", "afl"].into_iter().enumerate() {
            mode = mode.child(
                tool(
                    cx,
                    ("listen-mode", i),
                    ["SiP", "PFL", "AFL"][i],
                    room.listen == key,
                    move |v, _, _| {
                        v.send(Action::Console(
                            json!({"op":"console.room_listen","mode":key}),
                        ))
                    },
                )
                .w_full()
                .h(px(20.))
                .text_size(px(11.)),
            )
        }
        let statuses = stack()
            .gap(px(2.))
            .flex_1()
            .child(lamp(
                crate::tr("Солирование"),
                playing_solo && room.listen == "sip",
            ))
            .child(lamp(crate::tr("Изолировано"), isolated))
            .child(lamp(
                crate::tr("Прослушивание"),
                playing_solo && room.listen != "sip",
            ));
        let mut controls = stack()
            .flex_none()
            .w_full()
            .gap(px(3.))
            .child(pack().child(mode).child(statuses))
            .child(
                pack()
                    .pt(px(if compact { 1. } else { 16. }))
                    .child(self.room_dial(cx, room, Dial::Boost, knob))
                    .child(self.room_dial(cx, room, Dial::Background, knob)),
            )
            .child(pack().child(self.room_dial(cx, room, Dial::Dim, knob)))
            .child(
                pack()
                    .pt(px(if compact { 1. } else { 14. }))
                    .child(div().w(px(20.)))
                    .children(
                        [
                            crate::tr("Молча"),
                            crate::tr("Тише"),
                            crate::tr("Соло"),
                            crate::tr("Инв."),
                        ]
                        .into_iter()
                        .map(|n| label(n, INK).text_size(px(10.)).text_center().flex_1()),
                    ),
            );
        for (i, ch) in room.channels.iter().enumerate() {
            controls = controls.child(
                pack()
                    .child(label(["L", "R"][i], INK).w(px(20.)).text_center())
                    .child(toggle("cut", i + 1, ch.cut, ""))
                    .child(toggle("dim", i + 1, ch.dim, ""))
                    .child(toggle("solo", i + 1, ch.solo, ""))
                    .child(toggle("invert", i + 1, ch.invert, "")),
            );
        }
        controls = controls
            .child(
                pack()
                    .pt(px(6.))
                    .child(toggle("mono", 0, room.mono, crate::tr("Моно")).h(px(25.)))
                    .child(toggle("dim", 0, room.dim, crate::tr("Тише")).h(px(25.))),
            )
            .child(pack().child(toggle("cut", 0, room.cut, crate::tr("Молча")).h(px(30.))));
        let mut dock = stack()
            .w(px(186.))
            .h_full()
            .bg(rgb(BAR))
            .flex_none()
            .px(px(6.))
            .py(px(8.))
            .border_l_1()
            .border_color(rgb(BLACK))
            .child(
                stack()
                    .flex_1()
                    .id("control-room")
                    .overflow_y_scroll()
                    .child(controls)
                    .child(
                        stack()
                            .flex_1()
                            .min_h(px(if compact { 86. } else { 120. }))
                            .justify_center()
                            .child(pack().child(self.room_dial(
                                cx,
                                room,
                                Dial::Volume,
                                if compact { 38. } else { 58. },
                            ))),
                    ),
            );
        if let Some(master) = s.music.console.iter().find(|r| r.master) {
            let text = s
                .ports
                .active_output
                .iter()
                .map(|p| mixer::audio_port_name(p).trim_start_matches("playback_"))
                .collect::<Vec<_>>()
                .join(" / ");
            dock = dock
                .child(
                    label(crate::tr("Выход"), INK)
                        .text_size(px(10.5))
                        .text_center(),
                )
                .child(self.port_button(
                    cx,
                    &master.id,
                    false,
                    field(text).text_size(px(11.)).w_full().truncate(),
                ));
        }
        dock
    }
}
#[cfg(test)]
mod tests {
    use super::{Dial, caption, gain};
    #[test]
    fn zero_floor_for_monitor_only() {
        assert_eq!(gain(-80., (-80., 6.)), 0.);
        assert_eq!(gain(-90., (-20., 0.)), 0.1);
        assert_eq!(gain(-1., (0., 10.)), 1.);
        assert_eq!(gain(20., (0., 10.)), 10f64.sqrt());
        assert_eq!(caption(Dial::Dim.default_gain()), "-12,0 дБ");
    }
}
