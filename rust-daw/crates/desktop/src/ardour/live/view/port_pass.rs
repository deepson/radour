// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-port mode selector, ordered like GenericPluginUI in Ardour 9.8.
//! The live owner owns one pending or active pass. No timer in GPUI writes points.
use super::*;
use daw_control::engine::{FaderPass, Parameter};

#[derive(Clone)]
pub(super) struct Target {
    pub route: String,
    pub slot: String,
    pub index: u32,
}

const MODES: [&str; 5] = ["manual", "play", "write", "touch", "latch"];

impl Live {
    pub(super) fn writing_port(&self, route: &str, slot: &str, index: u32) -> Option<&FaderPass> {
        let p = self
            .fader_pass()
            .filter(|p| p.track == route && p.slot.as_deref() == Some(slot))?;
        if p.index == Some(index) {
            return Some(p);
        }
        if !p.indices.contains(&index) {
            return None;
        }
        Some(p.ports.iter().find(|q| q.index == Some(index)).unwrap_or(p))
    }
    pub(super) fn port_mode(&self, route: &str, slot: &str, index: u32) -> Option<&str> {
        self.writing_port(route, slot, index)
            .map(|p| p.mode.as_str())
            .or_else(|| {
                self.state
                    .as_ref()?
                    .pending_fader
                    .as_ref()
                    .filter(|p| {
                        p.track == route
                            && p.slot.as_deref() == Some(slot)
                            && p.index.is_none_or(|i| i == index)
                    })
                    .map(|p| p.mode.as_str())
            })
    }
    fn mode_target(&self) -> Option<(&Target, &Parameter)> {
        let t = self.menus.port.as_ref()?;
        let fx = self
            .state
            .as_ref()?
            .music
            .console
            .iter()
            .find(|r| r.id == t.route)?
            .slots
            .iter()
            .find(|p| p.id == t.slot)?;
        let p = fx
            .controls
            .iter()
            .find(|p| p.index == t.index && p.automation.is_some())?;
        Some((t, p))
    }
    pub(super) fn mode_checked(&self, n: usize) -> bool {
        let Some((t, p)) = self.mode_target() else {
            return false;
        };
        let m = self
            .port_mode(&t.route, &t.slot, t.index)
            .unwrap_or_else(|| {
                if p.automation.as_ref().is_some_and(|l| l.play) {
                    "play"
                } else {
                    "manual"
                }
            });
        MODES.get(n).is_some_and(|name| *name == m)
    }
    pub(super) fn mode_available(&self, n: usize) -> bool {
        let Some((t, p)) = self.mode_target() else {
            return false;
        };
        let Some(s) = self.state.as_ref() else {
            return false;
        };
        let trans = &s.snap.session.transport;
        if !self.pass_ready(s) {
            return false;
        }
        if n < 2 {
            return p.automation.as_ref().is_some_and(|l| !l.points.is_empty())
                || n == 0 && self.port_mode(&t.route, &t.slot, t.index).is_some();
        }
        let plan = super::super::PreparedFader {
            mixer: self.inline_slot(&t.route, &t.slot).is_none(),
            track: t.route.clone(),
            slot: Some(t.slot.clone()),
            index: Some(t.index),
            mode: String::new(),
        };
        !trans.record_enabled
            && self.can_shuttle()
            && plan.valid_slot(&s.music)
            && trans.sample + 2 * i64::from(s.snap.session.block_size) < s.snap.session.end
    }
    pub(super) fn apply_mode(&mut self, n: usize) {
        if !self.mode_available(n) || self.mode_checked(n) {
            return;
        }
        let Some((target, p)) = self.mode_target() else {
            return;
        };
        let Some(lane) = &p.automation else { return };
        let changed = !lane.points.is_empty() && lane.play != (n == 1);
        let Target { route, slot, index } = target.clone();
        if n < 2 {
            if changed {
                self.send(Action::Console(
                    json!({"op":"console.curve_mode","route":route,"slot":slot,
                    "index":index,"mode":MODES[n]}),
                ));
            } else {
                self.cancel_prepared();
            }
            return;
        }
        let mixer = self.inline_slot(&route, &slot).is_none();
        self.send(Action::Control(json!({"op":"automation.prepare","track":route,"slot":slot,"index":index,"mode":MODES[n],"mixer":mixer})));
    }
    pub(super) fn port_gesture(&self, route: &str, slot: &str, index: u32, value: f64, held: bool) {
        if let Some(s) = self.state.as_ref()
            && self.writing_port(route, slot, index).is_some()
        {
            self.queue_level(
                s.snap.version.revision,
                json!({"op":"automation.touch","track":route,
                "slot":slot,"index":index,"held":held,"value":value.clamp(0.,1.)}),
            );
        }
    }

    fn pass_ready(&self, s: &State) -> bool {
        let trans = &s.snap.session.transport;
        !self.failed
            && !self.offline
            && !self.waiting
            && !self.closing
            && !self.arming
            && s.punch.is_none()
            && trans.stopped
            && !trans.adjusting
            && !trans.exporting()
            && self.fader_pass().is_none()
    }
    fn group_mode(&self, route: &str, slot: &str) -> Option<&str> {
        self.fader_pass()
            .filter(|p| p.track == route && p.slot.as_deref() == Some(slot) && p.index.is_none())
            .map(|p| p.mode.as_str())
            .or_else(|| {
                self.state
                    .as_ref()?
                    .pending_fader
                    .as_ref()
                    .filter(|p| {
                        p.track == route && p.slot.as_deref() == Some(slot) && p.index.is_none()
                    })
                    .map(|p| p.mode.as_str())
            })
    }
    fn group_ready(&self, route: &str, slot: &str, n: usize) -> bool {
        let Some(s) = self.state.as_ref().filter(|s| self.pass_ready(s)) else {
            return false;
        };
        let Some(fx) = self.inline_slot(route, slot) else {
            return false;
        };
        if n < 2 {
            return fx
                .controls
                .iter()
                .filter_map(|p| p.automation.as_ref())
                .any(|l| !l.points.is_empty() && l.play != (n == 1))
                || (n == 0
                    && s.pending_fader
                        .as_ref()
                        .is_some_and(|p| p.track == route && p.slot.as_deref() == Some(slot)));
        }
        let plan = super::super::PreparedFader {
            mixer: false,
            track: route.into(),
            slot: Some(slot.into()),
            index: None,
            mode: String::new(),
        };
        !s.snap.session.transport.record_enabled
            && self.can_shuttle()
            && plan.valid_slot(&s.music)
            && s.snap.session.transport.sample + 2 * i64::from(s.snap.session.block_size)
                < s.snap.session.end
    }
    fn set_group_mode(&mut self, route: &str, slot: &str, n: usize) {
        if !self.group_ready(route, slot, n) {
            return;
        }
        if n >= 2 {
            self.send(Action::Control(
                json!({"op":"automation.prepare","track":route,"slot":slot,"mode":MODES[n]}),
            ));
            return;
        }
        let changed = self.inline_slot(route, slot).is_some_and(|fx| {
            fx.controls
                .iter()
                .filter_map(|p| p.automation.as_ref())
                .any(|l| !l.points.is_empty() && l.play != (n == 1))
        });
        if changed {
            self.send(Action::Console(
                json!({"op":"console.insert_mode","route":route,"slot":slot,"mode":MODES[n]}),
            ));
        } else {
            self.cancel_prepared();
        }
    }
    pub(super) fn group_bar(&self, cx: &Context<Self>, route: &str, slot: &str, width: f32) -> Div {
        let mut row = pack()
            .h(px(22.))
            .flex_none()
            .px_1()
            .gap(px(2.))
            .overflow_hidden()
            .child(
                label(
                    if width > 490. {
                        crate::tr("Вся автоматизация")
                    } else {
                        crate::tr("Все")
                    },
                    MUTED,
                )
                .text_size(px(11.))
                .flex_none(),
            );
        let Some(fx) = self.inline_slot(route, slot) else {
            return row;
        };
        let mode = self.group_mode(route, slot);
        let mut manual = false;
        let mut play = false;
        for l in fx
            .controls
            .iter()
            .filter_map(|p| p.automation.as_ref())
            .filter(|l| !l.points.is_empty())
        {
            manual |= !l.play;
            play |= l.play;
        }
        let names = if width < 430. {
            [
                crate::tr("Ручн."),
                crate::tr("Чтение"),
                crate::tr("Зап."),
                crate::tr("Кас."),
                crate::tr("Запир."),
            ]
        } else {
            [
                crate::tr("Вручную"),
                crate::tr("Проигрывание"),
                crate::tr("Запись"),
                crate::tr("Касание"),
                crate::tr("Запирание"),
            ]
        };
        for (n, title) in names.into_iter().enumerate() {
            let enabled = self.group_ready(route, slot, n);
            let active = match n {
                0 => mode.is_none() && !play,
                1 => mode.is_none() && play && !manual,
                _ => mode == Some(MODES[n]),
            };
            let writing = self.fader_pass().is_some_and(|p| p.writing);
            let classic = match (active, n) {
                (true, 2..) if writing => 0xb02823,
                (true, 2..) => 0x955410,
                (true, 1) => 0x2d6039,
                (true, 0) => 0x515b67,
                _ => 0x343638,
            };
            let (fill, edge) = Self::automation_colors(classic, active.then_some(n), writing);
            let (r, s) = (route.to_owned(), slot.to_owned());
            row = row.child(
                label(title, if enabled || active { INK } else { MUTED })
                    .text_size(px(11.))
                    .flex_none()
                    .h(px(19.))
                    .line_height(px(17.))
                    .px_1()
                    .text_center()
                    .rounded(px(3.))
                    .bg(rgb(fill))
                    .border_1()
                    .border_color(rgb(edge))
                    .when(enabled, |b| {
                        b.cursor_pointer()
                            .hover(|b| b.border_color(dialog_style::accent(0x9ea5ae)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    cx.stop_propagation();
                                    v.set_group_mode(&r, &s, n);
                                    cx.notify();
                                }),
                            )
                    }),
            );
        }
        row.when(width >= 590., |b| {
            b.child(
                label(crate::tr("  ПКМ — линия   ·   Shift — точно"), MUTED)
                    .text_size(px(10.))
                    .min_w_0()
                    .truncate(),
            )
        })
    }
    // Keep write and read distinguishable while leaving the short labels
    // readable even on the light inspector background.
    fn automation_colors(classic: u32, mode: Option<usize>, writing: bool) -> (u32, u32) {
        let Some(c) = dialog_style::current() else {
            return (classic, BLACK);
        };
        let accent = match mode {
            None => return (c.button, c.edge),
            Some(0) => c.accent,
            Some(1) => c.mint(),
            Some(_) if writing => c.alert(),
            Some(_) => {
                if c.light() {
                    0x9a5805
                } else {
                    0xf7ba65
                }
            }
        };
        (
            tint(accent, c.panel, if c.light() { 14 } else { 23 }),
            accent,
        )
    }
    /// Keep a full caption on the lane, a single glyph in a dense plugin panel.
    pub(super) fn mode_view(mode: Option<&str>, writing: bool, lane: Option<bool>) -> Div {
        let caption = match (mode, lane) {
            (Some("touch"), None) => "T",
            (Some("write"), None) => "W",
            (Some("latch"), None) => "L",
            (_, None) => "▾",
            (Some("touch"), _) => crate::tr("Касание"),
            (Some("write"), _) => crate::tr("Запись"),
            (Some("latch"), _) => crate::tr("Запир."),
            (_, Some(true)) => crate::tr("Чтение"),
            (_, Some(false)) => crate::tr("Вручную"),
        };
        let classic = if writing {
            0xba4238
        } else if mode.is_some() {
            0xaf731a
        } else if lane == Some(true) {
            0x397d3b
        } else {
            0x3e4144
        };
        let indicator = if writing || mode.is_some() {
            Some(2)
        } else if lane == Some(true) {
            Some(1)
        } else {
            None
        };
        let (fill, edge) = Self::automation_colors(classic, indicator, writing);
        label(caption, INK)
            .flex_none()
            .w(px(if lane.is_some() { 59. } else { 17. }))
            .h(px(18.))
            .line_height(px(16.))
            .text_size(px(11.))
            .text_center()
            .bg(rgb(fill))
            .border_1()
            .border_color(rgb(edge))
            .rounded(px(3.))
            .cursor_pointer()
            .hover(|bar| bar.border_color(dialog_style::accent(0x9ea5ae)))
    }
    pub(super) fn mode_button(
        &self,
        cx: &Context<Self>,
        route: &str,
        slot: &str,
        p: &Parameter,
    ) -> Div {
        let target = Target {
            route: route.into(),
            slot: slot.into(),
            index: p.index,
        };
        self.port_menu_button(cx, target, None)
    }
    pub(super) fn port_menu_button(
        &self,
        cx: &Context<Self>,
        target: Target,
        lane: Option<bool>,
    ) -> Div {
        let Target { route, slot, index } = &target;
        let mode = self.port_mode(route, slot, *index);
        let writing = self
            .writing_port(route, slot, *index)
            .is_some_and(|p| p.index.is_some() && p.writing);
        Self::mode_view(mode, writing, lane).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let page = if v.fader_pass().is_some() { 16 } else { 23 };
                v.open_header(page, e.position);
                v.menu_at = e.position;
                v.menus.port = Some(target.clone());
                cx.notify()
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{BLACK, Live, cinema, dialog_style};
    #[test]
    fn inspector_distinguishes_armed_writing_and_reading_in_each_theme() {
        let color = |mode, writing| Live::automation_colors(0x515b67, mode, writing);
        assert_eq!(color(Some(0), false), (0x515b67, BLACK));
        for (theme, _) in cinema::Theme::ALL {
            let palette = theme.palette();
            let _scope = dialog_style::enter(Some(palette));
            let reading = color(Some(1), false);
            let armed = color(Some(2), false);
            let writing = color(Some(2), true);
            assert_eq!(reading.1, palette.mint());
            assert_eq!(writing.1, palette.alert());
            assert_ne!(armed, writing);
            assert_ne!(armed, reading);
            assert_ne!(armed, color(Some(0), false));
        }
    }
}
