// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * Copyright (C) 2011-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2011-2012 David Robillard <d@drobilla.net>
 * Copyright (C) 2011-2016 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2014-2017 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2015 Tim Mayberry <mojofunk@gmail.com>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */

// MIX-01 and MIX-03. Pan detent, wheel steps and double click adapted for GPUI
// from https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/mono_panner.cc#L312-L449
// One native edit on release. The pointer preview stays on the client.
use super::*;
use std::{cell::Cell, rc::Rc};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Gain,
    Trim,
    Pan,
    Width,
}
use Kind::*;
impl Kind {
    fn op(self) -> &'static str {
        match self {
            Gain => "console.gain",
            Trim => "console.trim",
            Pan => "console.pan",
            Width => "console.width",
        }
    }
    fn index(self) -> u32 {
        match self {
            Gain => 0,
            Trim => 1,
            Pan => 3,
            Width => 4,
        }
    }
    fn current(self, r: &Strip) -> Option<f64> {
        match self {
            Gain => Some(r.gain),
            Trim => r.trim,
            Pan => r.pan,
            Width => r.width,
        }
    }
    fn writable(self, r: &Strip) -> bool {
        match self {
            Gain => r.writable,
            Trim => r.trim_writable,
            Pan => r.pan_writable,
            Width => r.width_writable,
        }
    }
    fn range(self, r: &Strip) -> (f64, f64) {
        match self {
            Gain => (0., r.max),
            Trim => (0.1, 10.),
            Pan => {
                let edge = r.width.unwrap_or_default().abs().min(1.) / 2.;
                (edge, 1. - edge)
            }
            Width => {
                let extent = (1. - (2. * r.pan.unwrap_or(0.5) - 1.).abs()).clamp(0., 1.);
                (-extent, extent)
            }
        }
    }
    fn text(self, value: f64) -> String {
        let number = match self {
            Gain | Trim if value <= 0. => return "−∞".into(),
            Gain | Trim => 20. * value.log10(),
            Pan => value * 200. - 100.,
            Width => value * 100.,
        };
        format!("{:.1}", if number.abs() < 0.05 { 0. } else { number }).replace('.', ",")
    }
    fn parse(self, text: &str, limits: (f64, f64)) -> Option<f64> {
        if self == Gain && matches!(text.trim(), "-inf" | "−∞" | "-∞" | "∞") {
            return Some(0.);
        }
        let n = text
            .trim()
            .replace(',', ".")
            .replace('−', "-")
            .parse::<f64>()
            .ok()?;
        if !n.is_finite() {
            return None;
        }
        let x = match self {
            Gain | Trim => 10f64.powf(n / 20.),
            Pan => (n + 100.) / 200.,
            Width => n / 100.,
        };
        (x >= limits.0 - 1e-8 && x <= limits.1 + 1e-8).then(|| x.clamp(limits.0, limits.1))
    }
    fn title(self) -> &'static str {
        match self {
            Gain => crate::tr("Фейдер, дБ"),
            Trim => crate::tr("Вход, дБ"),
            Pan => crate::tr("Панорама, %"),
            Width => crate::tr("Ширина, %"),
        }
    }
    fn edit(self, route: &str, x: f64) -> Action {
        if self == Gain
            && let Some(number) = vca::number(route)
        {
            return Action::Console(json!({"op":"console.vca_gain","number":number,"value":x}));
        }
        Action::Console(json!({"op":self.op(),"route":route,"value":x}))
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    slot: Option<String>,
    route: String,
    kind: Kind,
    text: String,
    replace: bool,
    limits: (f64, f64),
}
impl Entry {
    fn new(r: &Strip, kind: Kind) -> Self {
        Self {
            route: r.id.clone(),
            slot: None,
            kind,
            text: kind.text(kind.current(r).unwrap_or_default()),
            replace: true,
            limits: kind.range(r),
        }
    }
    fn vca(r: &daw_control::engine::Vca) -> Self {
        Self {
            route: r.id.clone(),
            slot: None,
            kind: Gain,
            text: Gain.text(r.gain),
            replace: true,
            limits: (0., r.max),
        }
    }
    fn send(r: &Strip, id: &str, a: &daw_control::engine::AuxSend) -> Self {
        let mut entry = Self::new(r, Gain);
        entry.slot = Some(id.into());
        entry.limits.1 = a.max;
        entry.text = Gain.text(a.gain);
        entry
    }
    fn edit(&self, value: f64) -> Action {
        if let Some(slot) = &self.slot {
            Action::Console(
                json!({"op":"console.send_gain","route":self.route,"slot":slot,"value":value}),
            )
        } else {
            self.kind.edit(&self.route, value)
        }
    }
    fn begin(&self, v: &mut Live) {
        v.menu = None;
        v.floating = None;
        v.status = format!(
            "{}   ·   {}…{}   ·   Enter / Esc",
            if self.slot.is_some() {
                crate::tr("Посыл, дБ")
            } else {
                self.kind.title()
            },
            self.kind.text(self.limits.0),
            self.kind.text(self.limits.1)
        );
        v.numeric = Some(self.clone());
    }
}
pub(super) struct Motion {
    revision: Option<u64>,
    route: String,
    cue_slot: Option<String>,
    recording: bool,
    kind: Kind,
    origin: Point<Pixels>,
    last_x: Pixels,
    extent: f64,
    base: f64,
    value: f64,
    limits: (f64, f64),
    detent: f64,
}
impl Motion {
    fn new(v: &Live, r: &Strip, kind: Kind) -> Self {
        let pass = v.strip_pass(r, kind.index());
        let x = pass.map_or_else(|| kind.current(r).unwrap_or_default(), |p| p.value);
        Self {
            route: r.id.clone(),
            revision: v.mixer_revision(),
            cue_slot: None,
            recording: pass.is_some(),
            kind,
            origin: Point::default(),
            last_x: px(0.),
            extent: 1.,
            base: x,
            value: x,
            limits: kind.range(r),
            detent: 0.,
        }
    }
    pub(super) fn start(&self, v: &mut Live, at: Point<Pixels>, extent: f64) {
        if self.recording {
            self.ride(v, true);
        }
        v.gesture = Some(Gesture::Knob(Motion {
            origin: at,
            last_x: at.x,
            extent: extent.max(1.),
            route: self.route.clone(),
            cue_slot: self.cue_slot.clone(),
            ..*self
        }));
    }
    pub(super) fn ride(&self, v: &Live, held: bool) {
        if self.recording {
            v.strip_gesture(&self.route, self.kind.index(), self.value, held);
        }
    }
    pub(super) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        if !self.recording && !v.check_mixer_revision(self.revision) {
            return;
        }
        let diff = f64::from(f32::from(at.x - self.last_x)) / self.extent;
        self.last_x = at.x;
        let x = match self.kind {
            Trim => self.base * 10f64.powf(f64::from(f32::from(self.origin.y - at.y)) / 96.),
            Width => self.value + 2. * diff,
            Pan if (self.value - 0.5).abs() < 0.006 => {
                self.detent += diff;
                if self.detent.abs() >= 0.048 {
                    let delta = self.detent.signum() * 0.006;
                    self.detent = 0.;
                    0.5 + delta
                } else {
                    0.5
                }
            }
            Pan => self.value + diff,
            Gain => return,
        };
        self.value = x.clamp(self.limits.0, self.limits.1);
        v.status = format!("{}   {}", self.kind.title(), self.kind.text(self.value));
        if self.recording {
            self.ride(v, !finish);
            return;
        }
        if (self.base - self.value).abs() > 1.0e-9 || v.adjusting.is_some() {
            let action = if let Some(id) = &self.cue_slot {
                Action::Console(
                    json!({"op":"console.send_pan","route":self.route,"slot":id,"value":self.value}),
                )
            } else {
                self.kind.edit(&self.route, self.value)
            };
            v.audition(action, finish);
        }
    }
}

impl Live {
    // Never infer a mixer control from its index alone. Plugin parameters
    // use exactly the same numbers, including zero on a group recording.
    fn strip_pass(&self, r: &Strip, index: u32) -> Option<&daw_control::engine::FaderPass> {
        let p = self.fader_pass()?;
        (p.track == r.id
            && p.index == Some(index)
            && r.slots
                .iter()
                .any(|s| s.kind == "fader" && Some(&s.id) == p.slot.as_ref()))
        .then_some(p)
    }
    pub(super) fn strip_muted(&self, r: &Strip) -> bool {
        self.strip_pass(r, 2).map_or(r.mute, |p| p.value >= 0.5)
    }
    fn strip_gesture(&self, route: &str, index: u32, value: f64, held: bool) -> bool {
        let Some(s) = self.state.as_ref() else {
            return false;
        };
        let Some(p) = s
            .music
            .console
            .iter()
            .find(|r| r.id == route)
            .and_then(|r| self.strip_pass(r, index))
        else {
            return false;
        };
        self.queue_level(s.snap.version.revision,json!({"op":"automation.touch","track":route,"slot":p.slot,"index":index,"held":held,"value":value,"native":true}));
        true
    }
    pub(super) fn strip_click(&self, a: &serde_json::Value) -> bool {
        let Some(route) = a["route"].as_str() else {
            return false;
        };
        if a["op"] == "console.mute" {
            return self.strip_gesture(route, 2, if a["enabled"] == true { 1. } else { 0. }, false);
        }
        let Some(value) = a["value"].as_f64() else {
            return false;
        };
        match a["op"].as_str() {
            Some("console.trim") => self.strip_gesture(route, 1, value, false),
            Some("console.pan") => self.strip_gesture(route, 3, value, false),
            Some("console.width") => self.strip_gesture(route, 4, value, false),
            Some("console.send_gain") => a["slot"]
                .as_str()
                .is_some_and(|slot| self.send_gesture(route, slot, value, false)),
            _ => false,
        }
    }
    fn send_gesture(&self, route: &str, slot: &str, value: f64, held: bool) -> bool {
        let Some(s) = self.state.as_ref() else {
            return false;
        };
        if self.writing_port(route, slot, 0).is_none() {
            return false;
        }
        self.queue_level(s.snap.version.revision,json!({"op":"automation.touch","track":route,"slot":slot,"index":0,"held":held,"value":value,"native":true}));
        true
    }
    // A remote edit can arrive between painting a fader, mouse-down
    // and the first motion (before audition() has a revision of its own).
    // Reject that obsolete relative offset. Never overwrite the newer edit.
    fn mixer_revision(&self) -> Option<u64> {
        self.state.as_ref().map(|s| s.snap.version.revision)
    }
    pub(super) fn check_mixer_revision(&mut self, revision: Option<u64>) -> bool {
        if revision.is_some() && self.mixer_revision() == revision {
            return true;
        }
        self.cancel_level();
        self.status = crate::tr("Микшер изменился во время жеста").into();
        false
    }
    pub(super) fn numeric_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(mut f) = self.numeric.take() else {
            return false;
        };
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let key = k.key.as_str();
        match key {
            "escape" => {
                self.status.clear();
                return true;
            }
            "enter" | "return" => {
                if let Some(value) = f.kind.parse(&f.text, f.limits) {
                    self.send(f.edit(value));
                    return true;
                }
                self.status = crate::i18n::message(
                    "Допустимый диапазон   {} … {}",
                    &[
                        format_args!("{}", f.kind.text(f.limits.0)),
                        format_args!("{}", f.kind.text(f.limits.1)),
                    ],
                );
                f.replace = true;
            }
            "a" | "ф" if ctrl => f.replace = true,
            "backspace" | "delete" => {
                if f.replace {
                    f.text.clear()
                } else {
                    f.text.pop();
                }
                f.replace = false;
            }
            _ => {
                let value = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else {
                    k.key_char.clone().or_else(|| {
                        Some(
                            match key {
                                "minus" => "-",
                                "period" => ".",
                                "comma" => ",",
                                _ => key,
                            }
                            .into(),
                        )
                    })
                };
                if let Some(text) = value.filter(|s| {
                    !s.is_empty()
                        && s.len() <= 16
                        && s.chars()
                            .all(|c| c.is_ascii_digit() || "+-−,.inf∞".contains(c))
                }) {
                    if f.replace {
                        f.text.clear();
                        f.replace = false
                    }
                    if f.text.len() + text.len() <= 16 {
                        f.text += &text;
                    }
                }
            }
        }
        self.numeric = Some(f);
        true
    }
    fn typed(&self, cx: &Context<Self>, route: &str, kinds: &[Kind]) -> Option<Div> {
        self.typed_field(cx, route, kinds, None)
    }
    fn typed_field(
        &self,
        cx: &Context<Self>,
        route: &str,
        kinds: &[Kind],
        slot: Option<&str>,
    ) -> Option<Div> {
        let edit = self
            .numeric
            .as_ref()
            .filter(|x| x.route == route && kinds.contains(&x.kind) && x.slot.as_deref() == slot)?;
        let valid = edit.kind.parse(&edit.text, edit.limits).is_some();
        let text = format!("{}{}", edit.text, if edit.replace { "" } else { "│" });
        Some(
            label(text, if valid { INK } else { 0xff9f90 })
                .bg(rgb(if edit.replace { 0x366687 } else { BLACK }))
                .h_full()
                .flex_1()
                .text_center()
                .text_size(px(11.))
                .border_1()
                .border_color(rgb(0x639cae))
                .overflow_hidden()
                .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                    v.numeric = None;
                    cx.notify()
                })),
        )
    }
    pub(super) fn gain_entry(&self, cx: &Context<Self>, r: &Strip, g: f64) -> Div {
        self.gain_reading(cx, Entry::new(r, Gain), r.writable, g)
    }
    pub(super) fn vca_reading(
        &self,
        cx: &Context<Self>,
        r: &daw_control::engine::Vca,
        g: f64,
    ) -> Div {
        self.gain_reading(cx, Entry::vca(r), r.writable, g)
    }
    pub(super) fn cue_reading(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        send: &daw_control::engine::CueSend,
        g: f64,
    ) -> Div {
        self.gain_reading(
            cx,
            Entry::send(r, &send.id, &send.level),
            send.level.writable,
            g,
        )
    }
    fn gain_reading(&self, cx: &Context<Self>, entry: Entry, editable: bool, g: f64) -> Div {
        if let Some(field) = self.typed_field(cx, &entry.route, &[Gain], entry.slot.as_deref()) {
            return field;
        }
        label(Gain.text(g), INK)
            .bg(rgb(BLACK))
            .flex_1()
            .h_full()
            .text_center()
            .text_size(px(11.))
            .cursor_text()
            .hover(|b| b.bg(rgb(0x263345)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !editable {
                        v.status =
                            crate::tr("Уровень управляется автоматизацией или группой").into()
                    } else if e.modifiers.control {
                        v.send(entry.edit(1.))
                    } else {
                        entry.begin(v)
                    }
                    cx.notify()
                }),
            )
    }
    pub(super) fn cue_motion(&self, r: &Strip, slot: &str, value: f64) -> (f64, Motion) {
        let mut motion = Motion::new(self, r, Pan);
        motion.cue_slot = Some(slot.into());
        motion.recording = false;
        motion.limits = (0., 1.);
        motion.base = value;
        motion.value = value;
        let display = match &self.gesture {
            Some(Gesture::Knob(m)) if m.route == r.id && m.cue_slot.as_deref() == Some(slot) => {
                m.value
            }
            _ => value,
        };
        (display, motion)
    }
    fn motion_value(&self, r: &Strip, kind: Kind) -> Option<f64> {
        if let Some(Gesture::Knob(m)) = &self.gesture
            && m.kind == kind
            && m.cue_slot.is_none()
            && m.route == r.id
        {
            Some(m.value)
        } else {
            self.strip_pass(r, kind.index())
                .map(|p| p.value)
                .or_else(|| kind.current(r))
        }
    }
    pub(super) fn strip_input(&self, cx: &Context<Self>, r: &Strip, caption: Div) -> Div {
        if let Some(field) = self.typed(cx, &r.id, &[Trim]) {
            return pack().h(px(20.)).child(field);
        }
        let body = pack().child(self.port_button(cx, &r.id, true, caption));
        let Some(g) = self.motion_value(r, Trim).filter(|_| r.inputs > 0) else {
            return body;
        };
        let angle = g.log10() as f32 * 2.35;
        let motion = Motion::new(self, r, Trim);
        let edit = Entry::new(r, Trim);
        let enabled = motion.recording || Trim.writable(r);
        let route = r.id.clone();
        let knob = div()
            .flex_none()
            .size(px(18.))
            .rounded_full()
            .border_1()
            .border_color(rgb(0x111111))
            .bg(shade(0x737373, 0x353535))
            .cursor_row_resize()
            .hover(|b| b.bg(rgb(0x697279)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, win, _| {
                        let mut path = PathBuilder::stroke(px(1.));
                        let dir = point(px(angle.sin()), px(-angle.cos()));
                        path.move_to(b.center() + dir * 1.5);
                        path.line_to(b.center() + dir * 7.5);
                        if let Ok(p) = path.build() {
                            win.paint_path(p, rgb(INK))
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    if enabled {
                        edit.begin(v)
                    }
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !enabled {
                        v.status = crate::tr("Усиление входа защищено").into()
                    } else if e.modifiers.control || e.click_count == 2 {
                        v.send(Trim.edit(&motion.route, 1.))
                    } else {
                        motion.start(v, e.position, 1.)
                    }
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let delta = f32::from(e.delta.pixel_delta(px(28.)).y);
                if enabled && delta != 0. {
                    let db = if e.modifiers.control { 0.1 } else { 0.5 };
                    v.send(Trim.edit(
                        &route,
                        (g * 10f64.powf(f64::from(delta.signum()) * db / 20.)).clamp(0.1, 10.),
                    ));
                    cx.notify()
                }
            }));
        body.child(knob)
    }
}
impl Live {
    pub(super) fn edit_pan(&mut self, route: &str, width: bool) {
        let Some(strip) = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == route))
        else {
            return;
        };
        let kind = if width { Width } else { Pan };
        if kind.writable(strip) {
            Entry::new(strip, kind).begin(self)
        }
    }
    pub(super) fn pan_strip(&self, cx: &Context<Self>, r: &Strip, tall: bool) -> Div {
        let body = div()
            .flex()
            .flex_none()
            .relative()
            .bg(rgb(BLACK))
            .h(px(if tall { 34. } else { 20. }));
        if let Some(field) = self.typed(cx, &r.id, &[Pan, Width]) {
            return body.child(field);
        }
        let center = self.motion_value(r, Pan).unwrap_or(0.5);
        let width = self.motion_value(r, Width);
        let bounds = Rc::new(Cell::new((0f32, 1f32, 0f32)));
        let read = bounds.clone();
        let bounds_for_menu = bounds.clone();
        let pan_motion = Motion::new(self, r, Pan);
        let width_motion = Motion::new(self, r, Width);
        let pan_entry = Entry::new(r, Pan);
        let stereo = !r.stereo_mode.is_empty();
        let width_entry = Entry::new(r, Width);
        let route = r.id.clone();
        let edit_pan = pan_motion.recording || Pan.writable(r);
        let edit_width = width_motion.recording || Width.writable(r);
        let limits = Pan.range(r);
        let segment = canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let length = f32::from(b.size.width);
                let h = f32::from(b.size.height);
                let split = if tall { h * 0.52 } else { h * 0.58 };
                bounds.set((f32::from(b.left()), length, f32::from(b.top()) + split));
                let x = (center as f32 * length).clamp(4., (length - 4.).max(4.));
                let half = width.unwrap_or_default() as f32 * length * 0.5;
                let track = |a: f32, y: f32| b.origin + point(px(a), px(y));
                let pixel = 1. / win.scale_factor();
                win.paint_quad(fill(
                    Bounds::new(track(length / 2., 0.), size(px(pixel), b.size.height)),
                    rgb(0x474747),
                ));
                win.paint_quad(fill(
                    Bounds::new(track(0., split), size(b.size.width, px(pixel))),
                    rgb(0x404040),
                ));
                let mut marker = PathBuilder::fill();
                marker.move_to(track(x - 4., 0.));
                for p in [
                    track(x + 4., 0.),
                    track(x + 4., split * 0.5),
                    track(x, split * 0.75),
                    track(x - 4., split * 0.5),
                ] {
                    marker.line_to(p)
                }
                marker.close();
                if let Ok(p) = marker.build() {
                    win.paint_path(p, rgb(0x3f9351))
                }
                for side in [-1., 1.] {
                    let end = if width.is_some() {
                        x + half * side
                    } else if side < 0. {
                        0.
                    } else {
                        length
                    };
                    let l = (end - 7.).clamp(0., (length - 14.).max(0.));
                    let y = split + pixel;
                    if width.is_some() {
                        let mut fill = PathBuilder::fill();
                        fill.move_to(track(x, h));
                        fill.line_to(track(l + 7., y));
                        fill.line_to(track(l + 7., h));
                        fill.close();
                        if let Ok(p) = fill.build() {
                            win.paint_path(p, rgb(0x4d617e))
                        }
                    }
                    win.paint_quad(fill(
                        Bounds::new(track(l, y), size(px(14.), px((h - y).max(0.)))),
                        rgb(0x485c78),
                    ));
                }
            },
        )
        .size_full();
        let mut row = body.child(segment).cursor_col_resize().overflow_hidden();
        if tall {
            for (s, text) in [(-1., crate::tr("Л")), (1., crate::tr("П"))] {
                let edge = if let Some(w) = width {
                    (center + s * w * 0.5).clamp(0., 1.)
                } else if s < 0. {
                    0.
                } else {
                    1.
                };
                row = row.child(
                    label(text, BLACK)
                        .absolute()
                        .left(relative(edge as f32))
                        .ml(px(if edge < 0.08 {
                            3.
                        } else if edge > 0.92 {
                            -11.
                        } else {
                            -4.
                        }))
                        .bottom_0()
                        .text_size(px(10.))
                        .line_height(px(14.)),
                );
            }
        }
        row.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let (left, length, split) = read.get();
                let is_width = width.is_some() && f32::from(e.position.y) >= split;
                let enabled = if is_width { edit_width } else { edit_pan };
                if !enabled {
                    v.status = crate::tr("Панорама управляется автоматизацией или группой").into();
                } else if e.modifiers.shift || e.click_count == 2 {
                    let fraction = (f32::from(e.position.x) - left) / length.max(1.);
                    let x = if is_width {
                        width_motion.limits.1
                    } else if e.modifiers.shift {
                        0.5
                    } else if fraction < 1. / 3. {
                        limits.0
                    } else if fraction > 2. / 3. {
                        limits.1
                    } else {
                        0.5
                    };
                    let m = if is_width { &width_motion } else { &pan_motion };
                    v.send(m.kind.edit(&m.route, x))
                } else if is_width {
                    width_motion.start(v, e.position, f64::from(length))
                } else {
                    pan_motion.start(v, e.position, f64::from(length + 1.))
                }
                cx.notify()
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if stereo && !e.modifiers.control {
                    v.pick(patchbay::Picker::Pan(pan_entry.route.clone()), e.position);
                } else if width.is_some() && f32::from(e.position.y) >= bounds_for_menu.get().2 {
                    if edit_width {
                        width_entry.begin(v)
                    }
                } else if edit_pan {
                    pan_entry.begin(v)
                }
                cx.notify()
            }),
        )
        .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
            cx.stop_propagation();
            let d = e.delta.pixel_delta(px(28.));
            let amount = f32::from(if d.y.abs() > d.x.abs() { d.y } else { d.x });
            if amount != 0. && edit_pan {
                let step = if e.modifiers.control {
                    1. / 180.
                } else {
                    5. / 180.
                };
                let new = (center - f64::from(amount.signum()) * step).clamp(limits.0, limits.1);
                v.send(Pan.edit(&route, new));
                cx.notify()
            }
        }))
    }
}

impl Live {
    pub(super) fn aux_level(&self, cx: &Context<Self>, r: &Strip, s: &Slot) -> Div {
        let Some(a) = &s.aux else { return div() };
        let meter = self.aux_meter(cx, r, &s.id, a, s.enabled, false);
        if let Some(pan) = a.panning.as_ref().filter(|p| p.writable) {
            return pack()
                .w_full()
                .h(px(16.))
                .child(meter.flex_1().min_w_0())
                .child(self.send_pan_strip(cx, r, &s.id, pan.position, true));
        }
        meter
    }
    pub(super) fn aux_meter(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        id: &str,
        a: &daw_control::engine::AuxSend,
        enabled: bool,
        reading: bool,
    ) -> Div {
        let mut row = pack().w_full().h(px(15.)).px(px(0.5));
        if let Some(field) = self.typed_field(cx, &r.id, &[Gain], Some(id)) {
            return row.child(field);
        }
        let max = a.max;
        let preview = self.slide_gain(&r.id, Some(id));
        let gain = preview
            .or_else(|| self.writing_port(&r.id, id, 0).map(|p| p.value))
            .unwrap_or(a.gain);
        let pos =
            |n: f64| daw_lab_core::ardour::gain_to_position((n * 2. / max).clamp(0., 2.)) as f32;
        let (level, unity) = (pos(gain), pos(1.));
        let bounds = Rc::new(Cell::new(Travel::default()));
        let read = bounds.clone();
        let shade_color = if enabled { 0x3e5674 } else { 0x404040 };
        let name = if reading || preview.is_some() {
            crate::i18n::message("{} дБ", &[format_args!("{}", Gain.text(gain))])
        } else {
            crate::tr("Посыл").into()
        };
        let mut bar = div()
            .flex_1()
            .h(px(13.))
            .border_1()
            .border_color(rgb(BLACK))
            .rounded(px(1.5))
            .relative()
            .bg(rgb(0x101010))
            .cursor_col_resize()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let width = f32::from(b.size.width);
                        bounds.set(travel(b, w.scale_factor(), false));
                        for (x, dx, c) in [
                            (0., level * width, shade_color),
                            (unity * width, 0.5, 0x89929f),
                        ] {
                            if dx > 0. {
                                w.paint_quad(fill(
                                    Bounds::new(
                                        b.origin + point(px(x), px(0.)),
                                        size(px(dx), b.size.height),
                                    ),
                                    rgb(c),
                                ));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .child(
                label(name, INK)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .text_center()
                    .line_height(px(11.))
                    .text_size(px(8.5)),
            );
        bar = self.watch_gain(cx, r, Some((id, a)), read, bar);
        row = row.child(bar);
        row
    }
}

// Movement and low-end reserves follow ArdourFader and FaderWidget.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/widgets/ardour_fader.cc#L425-L526
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/widgets/fader_widget.cc#L146-L204
#[derive(Clone, Copy, Default)]
pub(super) struct Travel {
    start: f32,
    span: f32,
    vertical: bool,
    dpi: f32,
}
pub(super) fn travel(b: Bounds<Pixels>, dpi: f32, vertical: bool) -> Travel {
    let (a, h) = if vertical {
        // The canvas is inset by a one-point border.
        (f32::from(b.origin.y) - 1., f32::from(b.size.height) + 2.)
    } else {
        (f32::from(b.origin.x), f32::from(b.size.width))
    };
    let start = (a * dpi).round() + if vertical { 7. } else { 6. };
    let end = ((a + h) * dpi).round();
    Travel {
        start,
        span: (end - start).max(1.),
        vertical,
        dpi,
    }
}
impl Travel {
    fn pixel(self, p: Point<Pixels>) -> f32 {
        (f32::from(if self.vertical { p.y } else { p.x }) * self.dpi).round()
    }
    fn absolute(self, px: f32) -> f64 {
        let f = ((px - self.start) / self.span).clamp(0., 1.);
        f64::from(if self.vertical { 1. - f } else { f })
    }
}
pub(super) struct Slide {
    revision: Option<u64>,
    recording: bool,
    entry: Entry,
    path: Travel,
    at: f32,
    pos: f64,
    moved: bool,
    shift: bool,
    ctrl: bool,
    value: f64,
}
impl Slide {
    pub(super) fn ride(&self, v: &Live, held: bool) {
        if self.recording
            && let Some(slot) = &self.entry.slot
        {
            v.send_gesture(&self.entry.route, slot, self.value, held);
            return;
        }
        if self.recording
            && let Some(s) = v.state.as_ref()
            && s.snap
                .session
                .transport
                .fader_pass()
                .is_some_and(|p| p.slot.is_none() && p.track == self.entry.route)
        {
            v.queue_level(s.snap.version.revision,json!({"op":"automation.touch","track":self.entry.route,"held":held,"value":self.value}));
        }
    }
    fn action(&self) -> Action {
        self.entry.edit(self.value)
    }
    fn set(&mut self, position: f64) {
        self.pos = position.clamp(0., 1.);
        self.value = daw_lab_core::ardour::position_to_gain(self.pos) * self.entry.limits.1 * 0.5;
    }
    pub(super) fn drag(&mut self, v: &mut Live, p: Point<Pixels>, finish: bool) {
        if !self.recording && !v.check_mixer_revision(self.revision) {
            return;
        }
        let now = self.path.pixel(p);
        if now != self.at {
            let sign = if self.path.vertical { -1. } else { 1. };
            let speed = match (self.ctrl, self.shift) {
                (true, true) => 0.005,
                (true, false) => 0.1,
                _ => 1.,
            };
            self.set(self.pos + sign * speed * f64::from((now - self.at) / self.path.span));
            self.at = now;
            self.moved = true;
        }
        if !self.moved {
            if !finish || !(self.ctrl || self.shift) {
                if finish {
                    self.ride(v, false);
                }
                return;
            }
            self.value = if self.shift { 1. } else { 0. };
        }
        if self.recording {
            self.ride(v, !finish);
            return;
        }
        v.status = crate::i18n::message("{} дБ", &[format_args!("{}", Gain.text(self.value))]);
        v.audition(self.action(), finish);
    }
}
impl Live {
    pub(super) fn slide_gain(&self, route: &str, slot: Option<&str>) -> Option<f64> {
        match &self.gesture {
            Some(Gesture::Level(s))
                if s.entry.route == route && s.entry.slot.as_deref() == slot =>
            {
                Some(s.value)
            }
            Some(Gesture::Level(s)) if slot.is_none() && s.entry.slot.is_none() => {
                let t = &self.state.as_ref()?.snap.session.transport;
                t.analysis.as_ref()?.linked.get(route).copied()
            }
            _ => None,
        }
    }
    pub(super) fn watch_gain(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        s: Option<(&str, &daw_control::engine::AuxSend)>,
        bounds: Rc<Cell<Travel>>,
        mut bar: Div,
    ) -> Div {
        let mut entry = Entry::new(r, Gain);
        let pass = match s {
            Some((id, _)) => self.writing_port(&r.id, id, 0),
            None => self
                .fader_pass()
                .filter(|p| p.slot.is_none() && p.track == r.id),
        };
        let recording = pass.is_some();
        let (mut editable, mut value) = (r.writable, r.gain);
        if let Some((id, a)) = s {
            editable = a.writable;
            value = a.gain;
            entry = Entry::send(r, id, a);
        }
        if let Some(active) = pass {
            editable = true;
            value = active.value;
            bar = bar.border_color(rgb(if self.fader_pass().is_some_and(|p| p.writing) {
                RED
            } else {
                0xe8a537
            }));
        }
        self.watch_slide(cx, entry, recording, editable, value, (bounds, bar))
    }
    pub(super) fn watch_vca(
        &self,
        cx: &Context<Self>,
        r: &daw_control::engine::Vca,
        bounds: Rc<Cell<Travel>>,
        bar: Div,
    ) -> Div {
        self.watch_slide(cx, Entry::vca(r), false, r.writable, r.gain, (bounds, bar))
    }
    fn watch_slide(
        &self,
        cx: &Context<Self>,
        entry: Entry,
        recording: bool,
        editable: bool,
        value: f64,
        (bounds, mut bar): (Rc<Cell<Travel>>, Div),
    ) -> Div {
        let revision = self.mixer_revision();
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            let map = bounds.clone();
            let entry = entry.clone();
            bar = bar.on_mouse_down(
                button,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !recording && !v.check_mixer_revision(revision) {
                        cx.notify();
                        return;
                    }
                    let path = map.get();
                    if recording && entry.slot.is_some() && button == MouseButton::Right {
                        v.status =
                            crate::tr("Пробел завершает запись посыла · Esc отменяет").into();
                    } else if recording && button == MouseButton::Right {
                        v.open_fader_menu(&entry.route, e.position);
                    } else if v.fader_pass().is_some() && !recording {
                        v.status = crate::tr("Этот проход записывает другой фейдер").into();
                    } else if !editable || path.span < 1. {
                        v.status =
                            crate::tr("Уровень управляется автоматизацией или группой").into();
                    } else if button == MouseButton::Right
                        || (!recording
                            && button == MouseButton::Left
                            && e.click_count == 2
                            && !e.modifiers.control
                            && !e.modifiers.shift)
                    {
                        entry.begin(v);
                    } else {
                        let at = path.pixel(e.position);
                        let pos = daw_lab_core::ardour::gain_to_position(
                            (value * 2. / entry.limits.1).clamp(0., 2.),
                        );
                        let mut slide = Slide {
                            revision,
                            recording,
                            entry: entry.clone(),
                            value,
                            pos,
                            path,
                            at,
                            shift: e.modifiers.shift,
                            ctrl: e.modifiers.control,
                            moved: false,
                        };
                        if button == MouseButton::Middle {
                            slide.set(path.absolute(at));
                            if recording {
                                slide.ride(v, false);
                            } else {
                                v.send(slide.action());
                            }
                        } else {
                            if recording {
                                slide.ride(v, true);
                            }
                            v.gesture = Some(Gesture::Level(slide));
                        }
                    }
                    cx.notify()
                }),
            );
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::Kind::*;
    #[test]
    fn native_fader_pixel_reserve() {
        use super::{Bounds, point, px, size, travel};
        let aux = travel(
            Bounds::new(point(px(294.5), px(0.)), size(px(103.), px(10.))),
            2.,
            false,
        );
        for (x, want) in [
            (589., 0.),
            (700., 0.34062421321868896),
            (740., 0.8121262788772583),
            (795., 2.),
        ] {
            let value = daw_lab_core::ardour::position_to_gain(aux.absolute(x));
            assert!((value - want).abs() < 0.000001);
        }
        let slider = travel(
            Bounds::new(point(px(0.), px(704.)), size(px(25.), px(250.))),
            2.,
            true,
        );
        assert_eq!(slider.span, 497.);
        assert_eq!(slider.absolute(slider.start), 1.);
        assert_eq!(slider.absolute(slider.start + slider.span), 0.);
    }
    #[test]
    fn decimal_gain() {
        let both = |s| Gain.parse(s, (0., 2.));
        assert_eq!(both("-6,5"), both("-6.5"));
        assert!((both("-6,5").unwrap() - 0.47315125896).abs() < 0.00000001);
        assert!(both("-inf") == Some(0.) && both("nan").is_none() && both("7").is_none());
        assert_eq!(Pan.parse("-50", (0., 1.)), Some(0.25));
        assert_eq!(Width.parse("-50", (-1., 1.)), Some(-0.5));
        assert_eq!(Trim.parse("-20", (0.1, 10.)), Some(0.1));
        assert!(Trim.parse("21", (0.1, 10.)).is_none());
    }
}
