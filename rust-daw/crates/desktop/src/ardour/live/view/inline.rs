// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-10. Strip controls share parameters, gestures and history with the
//! floating editor. The saved workspace only owns the choice of visible ports.
//! Gesture reference: gtk2_ardour/processor_box.cc, libs/widgets/{ardour_fader,
//! fader_widget}.cc. Ardour's six-pixel reserve is in device coordinates.
use super::*;
use daw_control::engine::Parameter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Controls {
    pub display: bool,
    pub ports: BTreeSet<u32>,
}
impl Default for Controls {
    fn default() -> Self {
        Self {
            display: true,
            ports: BTreeSet::new(),
        }
    }
}
impl Controls {
    pub(super) fn valid(&self) -> bool {
        self.ports.len() <= 512 && self.ports.last().is_none_or(|i| *i <= 65535)
    }
}
#[derive(Clone, Copy)]
pub(super) enum Change {
    Show(bool),
    Toggle(u32),
    Display,
}

/// Track and send levels use real amplitude, insert commands can also use
/// normalized interface positions. Pan's left endpoint is the top of a lane.
#[derive(Clone, Copy)]
enum Source {
    Insert,
    Send(f64),
    Trim,
    Mute,
    Pan(f64),
    Width(f64),
}
impl Source {
    fn choose(r: &Strip, slot: &Slot, p: &Parameter) -> Self {
        match (slot.kind.as_str(), p.index) {
            ("send", 0) => Self::Send(p.max),
            ("fader", 1) => Self::Trim,
            ("fader", 2) => Self::Mute,
            ("fader", 3) => Self::Pan(r.width.unwrap_or_default().abs().min(1.) * 0.5),
            ("fader", 4) => {
                Self::Width((1. - (2. * r.pan.unwrap_or(0.5) - 1.).abs()).clamp(0., 1.))
            }
            _ => Self::Insert,
        }
    }
    fn action(self, route: &str, slot: &str, index: u32, value: f64, normalized: bool) -> Action {
        let raw = if normalized {
            match self {
                Self::Send(max) => clips::gain(value) * max * 0.5,
                Self::Trim => 10f64.powf(value * 2. - 1.),
                Self::Pan(_) => 1. - value,
                Self::Width(_) => 2. * value - 1.,
                _ => value,
            }
        } else {
            value
        };
        let edit = match self {
            Self::Insert => {
                json!({"op":if normalized{"console.parameter"}else{"console.value"},"slot":slot,"route":route,"index":index,"value":raw})
            }
            Self::Send(max) => {
                json!({"op":"console.send_gain","slot":slot,"route":route,"value":raw.clamp(0.,max)})
            }
            Self::Trim => json!({"op":"console.trim","route":route,"value":raw.clamp(0.1,10.)}),
            Self::Mute => json!({"op":"console.mute","route":route,"enabled":raw>=0.5}),
            Self::Pan(edge) => {
                json!({"op":"console.pan","route":route,"value":raw.clamp(edge,1.-edge)})
            }
            Self::Width(reach) => {
                json!({"op":"console.width","route":route,"value":raw.clamp(-reach,reach)})
            }
        };
        Action::Console(edit)
    }
}

pub(super) struct Drag {
    source: Source,
    slot: String,
    route: String,
    index: u32,
    last: f32,
    factor: f32,
    scale: f64,
    unit: f64,
    click: Option<f64>,
    moved: bool,
    recording: bool,
}

fn adjust(unit: f64, dx: f32, scale: f64) -> f64 {
    (unit + f64::from(dx) * scale).clamp(0., 1.)
}

impl Drag {
    pub(super) fn release(&self, v: &Live) {
        if self.recording && self.moved {
            v.port_gesture(&self.route, &self.slot, self.index, self.unit, false);
        }
    }
    pub(super) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        let x = (f32::from(at.x) * self.factor).round();
        if x != self.last {
            self.moved = true;
            self.unit = adjust(self.unit, x - self.last, self.scale);
            self.last = x;
        } else if !finish {
            return;
        }
        if self.recording {
            if self.moved {
                v.port_gesture(&self.route, &self.slot, self.index, self.unit, !finish);
            }
        } else if self.moved {
            v.audition(
                self.source
                    .action(&self.route, &self.slot, self.index, self.unit, true),
                finish,
            );
        } else if let Some(value) = self.click {
            v.send(
                self.source
                    .action(&self.route, &self.slot, self.index, value, false),
            );
        }
    }
}

impl Live {
    pub(super) fn inline_slot(&self, id: &str, key: &str) -> Option<&Slot> {
        self.state
            .as_ref()?
            .music
            .console
            .iter()
            .find(|r| r.id == id)?
            .slots
            .iter()
            .find(|s| s.id == key && s.kind == "fx")
    }
    pub(super) fn configure_inline(
        &mut self,
        id: &str,
        key: &str,
        controls: Controls,
    ) -> Result<(), String> {
        let fx = self
            .inline_slot(id, key)
            .ok_or(crate::tr("Нет такой вставки в канале"))?;
        if !controls.valid()
            || !controls
                .ports
                .iter()
                .all(|index| fx.controls.iter().any(|p| p.index == *index))
        {
            return Err(crate::tr("Нет такого регулятора в этой вставке").into());
        }
        let clear = controls == Controls::default();
        if clear && self.views.tracks.inline(id, key).is_none() {
            return Ok(());
        }
        self.channel_view(id, |l| {
            if clear {
                l.inserts.remove(key);
            } else {
                l.inserts.insert(key.into(), controls);
            }
        });
        Ok(())
    }
    pub(super) fn change_inline(&mut self, id: &str, key: &str, cmd: Change) {
        let mut controls = self
            .views
            .tracks
            .inline(id, key)
            .cloned()
            .unwrap_or_default();
        match cmd {
            Change::Display => controls.display = !controls.display,
            Change::Toggle(index) => {
                if !controls.ports.insert(index) {
                    controls.ports.remove(&index);
                }
            }
            Change::Show(show) => {
                let Some(fx) = self.inline_slot(id, key) else {
                    return;
                };
                controls.ports = fx
                    .controls
                    .iter()
                    .filter(|_| show)
                    .map(|p| p.index)
                    .collect();
            }
        }
        if let Err(msg) = self.configure_inline(id, key, controls) {
            self.status = msg
        }
    }

    pub(super) fn inline_bar(
        &self,
        cx: &Context<Self>,
        route: &str,
        slot: &str,
        p: &Parameter,
    ) -> Div {
        self.control_bar(cx, route, slot, p, None)
    }

    /// The same port in a lane and in its processor shares the gesture,
    /// readback, fine adjustment and automation pass.
    pub(super) fn control_bar(
        &self,
        cx: &Context<Self>,
        route: &str,
        slot: &str,
        p: &Parameter,
        header: Option<(&Strip, &Slot, Option<f64>)>,
    ) -> Div {
        let lane = header.is_some();
        let source = header.map_or(Source::Insert, |(r, fx, _)| Source::choose(r, fx, p));
        let dragging = header.and_then(|(_, _, unit)| unit);
        let (rid, sid) = (route.to_owned(), slot.to_owned());
        let index = p.index;
        let active = p.automation.as_ref().is_some_and(|a| a.play);
        let pass = self.writing_port(route, slot, index);
        let recording = pass.is_some();
        let unit = match &self.gesture {
            Some(Gesture::Inspector(inspector::Motion::Inline(d)))
                if d.slot == slot && d.index == index =>
            {
                d.unit
            }
            Some(Gesture::Inspector(inspector::Motion::Control {
                slot: s,
                index: i,
                preview,
                ..
            })) if s == slot && *i == index => *preview,
            _ => dragging
                .or_else(|| pass.and_then(|m| m.unit))
                .unwrap_or(p.unit),
        }
        .clamp(0., 1.);
        let normal = p.normal;
        let low = p.min;
        let toggle = p.toggle.then_some(if unit >= 0.5 { low } else { p.max });
        let read = std::rc::Rc::new(std::cell::Cell::new(1f32));
        let write = read.clone();
        let display = if dragging.is_some()
            || lane
                && matches!(&self.gesture,Some(Gesture::Inspector(inspector::Motion::Inline(d))) if d.slot==slot && d.index==index && d.moved)
        {
            format!("{:.1} %", unit * 100.)
        } else {
            pass.and_then(|m| m.display.as_deref())
                .unwrap_or(&p.display)
                .trim()
                .replace('.', ",")
        };
        let hint: SharedString = format!("{}: {}", p.label, display).into();
        let mut bar = div()
            .h(px(if lane { 20. } else { 13. }))
            .relative()
            .w_full()
            .flex_none()
            .rounded(px(2.))
            .border_1()
            .border_color(rgb(BLACK))
            .bg(rgb(0x171719))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(relative(unit as f32))
                    .bg(if recording {
                        shade(0xb87545, 0x9a4935)
                    } else if active {
                        shade(0x527251, 0x405845)
                    } else if !p.writable {
                        shade(0x626264, 0x454545)
                    } else {
                        shade(0x526989, 0x324760)
                    }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, _, _| write.set(bounds.size.width.into()),
                )
                .size_full(),
            )
            .child(
                label(
                    if lane { display } else { p.label.clone() },
                    if active && !lane { GREEN } else { INK },
                )
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .line_height(px(if lane { 18. } else { 11. }))
                .text_size(px(if lane { 12. } else { 9.8 }))
                .when(lane, |bar| bar.pl_1())
                .when(!lane, |bar| bar.text_center())
                .truncate(),
            );
        if !lane && p.automation.is_some() {
            let (r, s) = (rid.clone(), sid.clone());
            bar = bar.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.reveal_parameter(&r, &s, index, true);
                    cx.notify()
                }),
            );
        }
        if recording || (p.writable && self.fader_pass().is_none()) {
            let (r, s) = (rid.clone(), sid.clone());
            let [small, large] = if matches!(source, Source::Insert) {
                p.increments
            } else {
                [0.005, 0.025]
            };
            bar = bar
                .cursor_col_resize()
                .hover(|bar| bar.border_color(rgb(0x7d99b6)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if v.gesture.is_some() {
                            return;
                        }
                        if let Some(value) = toggle {
                            let value = if e.modifiers.shift { normal } else { value };
                            if recording {
                                v.port_gesture(
                                    &r,
                                    &s,
                                    index,
                                    if value > low { 1. } else { 0. },
                                    false,
                                );
                            } else {
                                v.send(source.action(&r, &s, index, value, false));
                            }
                        } else {
                            let fine = e.modifiers.control || e.modifiers.platform;
                            let scale = if fine && e.modifiers.alt {
                                0.005
                            } else if fine {
                                0.1
                            } else {
                                1.
                            };
                            let click = if e.modifiers.shift {
                                Some(normal)
                            } else if fine {
                                Some(low)
                            } else {
                                None
                            };
                            v.gesture = Some(Gesture::Inspector(inspector::Motion::Inline(Drag {
                                source,
                                route: r.clone(),
                                slot: s.clone(),
                                index,
                                last: (f32::from(e.position.x) * v.factor).round(),
                                factor: v.factor,
                                click,
                                moved: false,
                                unit,
                                recording,
                                scale: scale
                                    / f64::from(((read.get() * v.factor).round() - 6.).max(1.)),
                            })));
                        }
                        cx.notify()
                    }),
                );
            if !recording && !p.toggle && large > 0. {
                bar = bar.on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                    if e.modifiers.shift || v.gesture.is_some() || v.floating.is_some() {
                        return;
                    }
                    let delta = e.delta.pixel_delta(px(28.));
                    let dy = f32::from(delta.y);
                    if dy == 0. {
                        return;
                    }
                    cx.stop_propagation();
                    let fine = e.modifiers.control || e.modifiers.platform;
                    let step = if fine && e.modifiers.alt {
                        small * 0.05
                    } else if fine {
                        small
                    } else {
                        large
                    };
                    let value = adjust(unit, dy.signum(), step);
                    if value != unit {
                        v.send(source.action(&rid, &sid, index, value, true));
                        cx.notify();
                    }
                }));
            }
        }
        if lane {
            return div().flex_1().min_w_0().child(bar);
        }
        div().flex_none().w_full().px(px(0.5)).child(
            bar.id(SharedString::from(format!("inline-{route}-{slot}-{index}")))
                .tooltip(move |_, app| app.new(|_| icons::Hint(hint.clone())).into()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::adjust;
    #[test]
    fn drag_clamps_and_returns_without_dead_zone() {
        let scale = 1. / 100.;
        assert!((adjust(1., -26., scale) - 0.74).abs() < 1e-8);
        assert_eq!(adjust(adjust(0.9, 82., scale), -1., scale), 0.99);
        assert_eq!(adjust(adjust(0.3, -82., scale), 1., scale), 0.01);
    }
}
