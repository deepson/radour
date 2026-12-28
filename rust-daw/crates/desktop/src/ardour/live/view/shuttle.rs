// SPDX-License-Identifier: GPL-3.0-or-later
//! Compare Ardour 9.8 gtk2_ardour/shuttle_control.cc, mouse_shuttle,
//! fract_as_speed, on_button_release_event. The engine is asynchronous.
//! Only the newest motion matters. Release must supersede every motion.
use super::*;
use std::{cell::Cell, rc::Rc};

pub(super) const RATES: [f64; 7] = [-1., -0.5, 0., 0.5, 1., 1.5, 2.];
const WIDTH: f32 = 60.;
const KNOB: f32 = 12.;
const RADIUS: f32 = (WIDTH - KNOB) * 0.5;
fn rate(dx: f32, limit: f64) -> f64 {
    // XInput absolute events can miss an exact detent by ~0.02 logical px.
    let nearest = (dx * 2.).round() * 0.5;
    let dx = if (dx - nearest).abs() < 0.05 {
        nearest
    } else {
        dx
    };
    let f = f64::from((dx / RADIUS).clamp(-1., 1.));
    if dx.abs() < 1.0 {
        0.
    } else {
        (limit * f * f).max(0.0625).copysign(f)
    }
}
fn thumb(speed: f64, limit: f64) -> f32 {
    ((speed.abs() / limit).min(1.).sqrt().copysign(speed) as f32) * RADIUS
}
#[derive(Default)]
pub(super) struct Shuttle {
    center: Rc<Cell<f32>>,
    prior: Option<f64>,
    last: f64,
    pending: Option<f64>,
    wanted: Option<f64>,
}
impl Shuttle {
    pub fn held(&self) -> bool {
        self.prior.is_some()
    }
}
impl Live {
    fn shuttle_limit(&self) -> f64 {
        if self.views.current.limit_shuttle {
            1.5
        } else {
            2.
        }
    }
    pub(super) fn shuttle_speed(&self) -> f64 {
        self.state
            .as_ref()
            .and_then(|s| s.snap.session.transport.analysis.as_ref())
            .map_or(0., |a| a.speed)
    }
    pub(super) fn shuttle_status(&self) -> Value {
        json!({"center":self.shuttle.center.get(),"limit":self.shuttle_limit(),"held":self.shuttle.held(),"queued":self.shuttle.wanted,"speed":self.shuttle_speed()})
    }
    pub(super) fn can_shuttle(&self) -> bool {
        !self.closing
            && !self.arming
            && !self.offline
            && !self.failed
            && self.state.as_ref().is_some_and(|s| {
                let t = &s.snap.session.transport;
                !t.exporting()
                    && s.punch.is_none()
                    && t.fader_pass().is_none()
                    && !t.adjusting
                    && !t.record_enabled
                    && t.analysis
                        .as_ref()
                        .is_some_and(|a| !a.loop_play && !a.range_play && a.row < 0)
            })
    }
    pub(super) fn speed_key(&mut self, k: &Keystroke) -> bool {
        if self.views.current.lab_keys || !self.can_shuttle() {
            return false;
        }
        let m = k.modifiers;
        if k.key == "space"
            && (self.shuttle.pending.is_some() || self.shuttle.wanted.is_some())
            && !m.shift
            && !m.control
            && !m.alt
            && !m.platform
        {
            self.shuttle_to(0.);
            return true;
        }
        if !m.shift || m.control || m.alt || m.platform {
            return false;
        }
        let forwards = match k.key.as_str() {
            "up" | "right" => true,
            "down" | "left" => false,
            _ => return false,
        };
        let direction = if forwards { 1. } else { -1. };
        let mut speed = direction;
        if matches!(k.key.as_str(), "left" | "right") {
            // Existing picture stepping takes precedence over winding.
            if self.state.as_ref().is_some_and(|s| s.film.is_some()) {
                return false;
            }
            let last = self
                .shuttle
                .wanted
                .or(self.shuttle.pending)
                .unwrap_or_else(|| self.shuttle_speed());
            if last * direction > 0. {
                // Ardour 9.8 ARDOUR_UI::transport_ffwd_rewind, tape mode:
                // each key repeat advances one semitone in this direction.
                speed = direction * (last.abs() * 2f64.powf(1. / 12.)).min(self.shuttle_limit());
            }
        }
        self.shuttle_to(speed);
        true
    }
    pub(super) fn flush_shuttle(&mut self) {
        if self.waiting {
            return;
        }
        self.shuttle.pending = None;
        if let Some(speed) = self.shuttle.wanted.take()
            && self.can_shuttle()
        {
            self.shuttle.pending = Some(speed);
            self.send(Action::Control(
                json!({"op":"transport.shuttle","speed":speed}),
            ));
        }
    }
    pub(super) fn shuttle_to(&mut self, speed: f64) {
        self.shuttle.wanted = Some(speed);
        self.flush_shuttle();
    }
    pub(super) fn end_shuttle(&mut self) -> bool {
        if let Some(speed) = self.shuttle.prior.take() {
            self.shuttle_to(speed);
            return true;
        }
        false
    }
    pub(super) fn move_shuttle(&mut self, x: Pixels) {
        let speed = rate(
            f32::from(x) - self.shuttle.center.get(),
            self.shuttle_limit(),
        );
        if speed != self.shuttle.last {
            self.shuttle.last = speed;
            self.shuttle_to(speed);
        }
    }
    pub(super) fn shuttle_rail(&self, cx: &Context<Self>) -> Stateful<Div> {
        let center = self.shuttle.center.clone();
        let speed = if self.shuttle.held() {
            self.shuttle.last
        } else {
            self.shuttle_speed()
        };
        let enabled = self.can_shuttle();
        let left = RADIUS + thumb(speed, self.shuttle_limit());
        div()
            .relative()
            .flex_none()
            .w(px(WIDTH))
            .h(px(24.))
            .cursor_col_resize()
            .child(
                canvas(
                    move |b, _, _| center.set(f32::from(b.center().x)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(11.))
                    .w_full()
                    .h(px(3.))
                    .bg(rgb(BLACK))
                    .rounded(px(1.)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(WIDTH * 0.5))
                    .top(px(5.))
                    .w(px(1.))
                    .h(px(14.))
                    .bg(rgb(0x838388)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(1.))
                    .w(px(KNOB))
                    .h(px(22.))
                    .border_1()
                    .border_color(rgb(BLACK))
                    .rounded(px(3.))
                    .bg(if self.shuttle.held() {
                        shade(0x49994f, 0x195626)
                    } else {
                        shade(0x595959, 0x282929)
                    }),
            )
            .when(!enabled, |el| el.opacity(0.5))
            .id("shuttle")
            .tooltip(|_, app| {
                app.new(|_| {
                    icons::Hint(
                        crate::tr(
                            "Потяните для прослушивания. ПКМ — скорость, Shift + щелчок — назад ×1",
                        )
                        .into(),
                    )
                })
                .into()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !v.can_shuttle() || v.waiting || v.gesture.is_some() {
                        v.status = crate::tr(
                            "Перемотка доступна при обычном воспроизведении или остановке",
                        )
                        .into();
                    } else if e.modifiers.shift {
                        v.shuttle_to(-1.);
                    } else {
                        let prior = v.shuttle_speed();
                        v.shuttle.prior = Some(prior);
                        v.shuttle.last = prior;
                        v.move_shuttle(e.position.x);
                    }
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !v.shuttle.held() {
                        v.open_header(15, e.position);
                        v.menu_at = e.position;
                        cx.notify()
                    }
                }),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::{rate, thumb};
    #[test]
    fn bounded_symmetric_curve_and_inverse_for_both_rails() {
        for limit in [1.5, 2.] {
            for dx in [0., 7., 12., 18., 24.] {
                let speed = rate(dx, limit);
                assert_eq!(speed, -rate(-dx, limit));
                assert!((dx - thumb(speed, limit)).abs() < 0.0001);
            }
            assert_eq!(rate(-100., limit), -limit);
            assert_eq!(rate(12., limit), limit * 0.25);
            assert_eq!(rate(1., limit), 0.0625);
            assert_eq!(rate(0.5, limit), 0.);
        }
    }
}
