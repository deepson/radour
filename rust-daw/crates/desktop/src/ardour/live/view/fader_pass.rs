// SPDX-License-Identifier: GPL-3.0-or-later
//! One explicit fader pass. Transport stop commits, Escape restores the
//! original automation. Motion samples can be coalesced by the live host.
use super::*;
use daw_control::engine::FaderPass;
// The per-strip picker follows Ardour's Manual, Play, Write, Touch, Latch order.
// The Transport menu also exposes immediate start and finish commands.
pub(super) const STRIP_ACTION: [usize; 5] = [0, 1, 4, 2, 3];
const MODES: [&str; 3] = ["touch", "latch", "write"];

impl Live {
    pub(super) fn fader_pass(&self) -> Option<&FaderPass> {
        self.state.as_ref()?.snap.session.transport.fader_pass()
    }
    fn prepared(&self, track: &str) -> Option<&str> {
        self.state
            .as_ref()?
            .pending_fader
            .as_ref()
            .filter(|p| p.slot.is_none() && p.track == track)
            .map(|p| p.mode.as_str())
    }
    pub(super) fn cancel_prepared(&mut self) -> bool {
        if let Some(p) = self.state.as_ref().and_then(|s| s.pending_fader.as_ref()) {
            let mut cmd = json!(p);
            cmd["op"] = json!("automation.prepare");
            cmd["mode"] = json!("none");
            self.send(Action::Control(cmd));
            return true;
        }
        false
    }
    pub(super) fn fader_menu_available(&self, n: usize) -> bool {
        if n >= 5 {
            return self.fader_pass().is_some();
        }
        let Some(s) = self.state.as_ref() else {
            return false;
        };
        let t = &s.snap.session.transport;
        let Some(lane) = s.shapes.lanes.get(&self.selected) else {
            return false;
        };
        let ready = lane.editable
            && !self.waiting
            && !self.offline
            && !self.failed
            && s.punch.is_none()
            && !t.exporting()
            && t.stopped
            && !t.adjusting
            && self.fader_pass().is_none();
        if n < 2 {
            return ready
                && (!lane.curve.points.is_empty()
                    || (n == 0 && self.prepared(&self.selected).is_some()));
        }
        ready
            && (lane.enabled || lane.curve.points.is_empty())
            && self.can_shuttle()
            && t.sample + 2 * i64::from(s.snap.session.block_size) < s.snap.session.end
    }
    pub(super) fn fader_menu_checked(&self, n: usize) -> bool {
        if let Some(mode) = self
            .fader_pass()
            .filter(|p| p.slot.is_none() && p.track == self.selected)
            .map(|p| p.mode.as_str())
            .or_else(|| self.prepared(&self.selected))
        {
            return n >= 2 && MODES.get(n - 2).is_some_and(|m| *m == mode);
        }
        n < 2
            && self
                .state
                .as_ref()
                .and_then(|s| s.shapes.lanes.get(&self.selected))
                .is_some_and(|l| l.enabled == (n == 1))
    }
    pub(super) fn run_fader_menu(&mut self, n: usize, prepare: bool) {
        if !self.fader_menu_available(n) {
            return;
        }
        match n {
            0 | 1
                if self.prepared(&self.selected).is_some()
                    && self.state.as_ref().unwrap().shapes.lanes[&self.selected].enabled
                        == (n == 1) =>
            {
                self.cancel_prepared();
            }
            0 | 1 if !self.fader_menu_checked(n) => self.send(Action::Clip(
                json!({"op":"automation.enable","track":self.selected,"enabled":n==1}),
            )),
            2..=4 => {
                if !self.has_gain_lane(&self.selected) {
                    self.show_gain_for_selected();
                }
                self.send(Action::Control(
                    json!({"op":if prepare {"automation.prepare"} else {"automation.pass_start"},"track":self.selected,"mode":MODES[n-2]}),
                ));
            }
            5 | 6 => self.end_fader(n == 6),
            _ => (),
        }
    }
    pub(super) fn end_fader(&mut self, cancel: bool) {
        if matches!(
            self.gesture,
            Some(Gesture::Level(_) | Gesture::Inspector(_) | Gesture::Knob(_))
        ) {
            self.cancel_drag();
        }
        self.send(Action::Control(
            json!({"op":"automation.pass_end","cancel":cancel}),
        ));
    }
    pub(super) fn fader_key(&mut self, key: &Keystroke) -> bool {
        if self.fader_pass().is_none() || self.menu.is_some() {
            return false;
        }
        if matches!(key.key.as_str(), "escape" | "space") {
            self.end_fader(key.key == "escape");
            return true;
        }
        false
    }
    pub(super) fn open_fader_menu(&mut self, track: &str, at: Point<Pixels>) {
        self.choose(track);
        self.open_header(if self.fader_pass().is_some() { 16 } else { 17 }, at);
        self.menu_at = at;
    }
    pub(super) fn has_gain_lane(&self, route: &str) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == route))
            .is_some_and(|r| {
                self.shown_lanes(route).iter().any(|key| {
                    key.index == 0 && key.find(r).is_some_and(|(slot, _, _)| slot.kind == "fader")
                })
            })
    }
    pub(super) fn gain_lane_mode(&self, cx: &Context<Self>, r: &Strip, play: bool) -> Div {
        let pass = self
            .fader_pass()
            .filter(|p| p.slot.is_none() && p.track == r.id);
        let mode = pass
            .map(|p| p.mode.as_str())
            .or_else(|| self.prepared(&r.id));
        let track = r.id.clone();
        Self::mode_view(mode, pass.is_some_and(|p| p.writing), Some(play)).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.open_fader_menu(&track, e.position);
                cx.notify()
            }),
        )
    }
    pub(super) fn fader_badge(&self, cx: &Context<Self>, route: &str, narrow: bool) -> Div {
        let Some(l) = self.state.as_ref().and_then(|s| s.shapes.lanes.get(route)) else {
            return label(
                if narrow {
                    crate::tr("дБ")
                } else {
                    crate::tr("дБFS")
                },
                MUTED,
            )
            .text_size(px(9.))
            .flex_1()
            .text_center();
        };
        let pass = self
            .fader_pass()
            .filter(|p| p.slot.is_none() && p.track == route);
        let prepared = self.prepared(route);
        let mode = if let Some(name) = pass.map(|p| p.mode.as_str()).or(prepared) {
            match name {
                "write" => "Write",
                "touch" => "Touch",
                _ => "Latch",
            }
        } else if l.enabled {
            crate::tr("Чтение")
        } else {
            crate::tr("Ручн.")
        };
        let track = route.to_owned();
        let other = track.clone();
        let bg = if pass.is_some_and(|p| p.writing) {
            0xb02823
        } else if pass.is_some() || prepared.is_some() {
            0x955410
        } else if l.enabled {
            0x2d6039
        } else {
            0x282828
        };
        label(
            if narrow {
                mode.chars().next().unwrap().to_string()
            } else {
                mode.into()
            },
            INK,
        )
        .text_size(px(10.))
        .line_height(px(12.))
        .flex_1()
        .h_full()
        .text_center()
        .bg(rgb(bg))
        .cursor_pointer()
        .hover(|b| b.bg(rgb(0x51637a)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.open_fader_menu(&track, e.position);
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.open_fader_menu(&other, e.position);
                cx.notify();
            }),
        )
    }
}
