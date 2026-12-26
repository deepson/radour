// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-06. One time selection on a native parameter, independent of the
// audio clipboard. Nothing on the parent playlist is selected by this drag.
use super::*;
use fx_lane::Endpoint;
use serde::Serialize;

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(super) struct Selection {
    pub route: String,
    pub key: Endpoint,
    pub span: Option<(i64, i64)>,
}

impl Selection {
    pub fn matches(&self, route: &str, key: &Endpoint) -> bool {
        self.route == route && self.key == *key
    }
    pub fn edit(&self, mode: &str, at: i64, delta: f64) -> Option<Action> {
        let (start, end) = if mode == "paste" {
            (at, at)
        } else {
            self.span?
        };
        Some(Action::Console(
            json!({"op":"console.curve_splice","route":self.route,"slot":self.key.slot,
            "index":self.key.index,"mode":mode,"start":start,"end":end,"delta":delta}),
        ))
    }
}

pub(super) struct Sweep {
    target: Selection,
    first: i64,
    origin: Point<Pixels>,
    scale: Scale,
    bypass: bool,
    lift: bool,
    pub delta: f64,
}

impl Sweep {
    pub fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        let Some(s) = v.state.as_ref() else { return };
        let end = s.snap.session.end;
        let t = v.snap_pointer(self.scale, at.x, self.bypass).clamp(0, end);
        let dx = f32::from(at.x - self.origin.x);
        let dy = (f32::from(self.origin.y - at.y) * self.scale.dpi).round() / self.scale.dpi;
        if self.lift && dx.abs() > 3. && dx.abs() > dy.abs() {
            self.lift = false;
        }
        if self.lift {
            self.delta = if dy.abs() >= 1.5 {
                f64::from(dy / 51.5).clamp(-1., 1.)
            } else {
                0.
            };
        } else {
            self.delta = 0.;
            self.target.span = (self.first != t).then_some((self.first.min(t), self.first.max(t)));
        }
        if !finish {
            return;
        }
        let old = (v.selected.clone(), v.edit.clone());
        v.edit.clear();
        v.selected = self.target.route.clone();
        v.edit.curve = Some(self.target.clone());
        v.selection_checkpoint(old);
        if self.delta != 0. {
            if let Some(cmd) = self.target.edit("offset", 0, self.delta) {
                v.send(cmd);
            }
        } else if self.target.span.is_none() {
            v.send(Action::Seek(t));
        } else {
            v.status =
                "Автоматизация   ·   Ctrl+C / Ctrl+X / Ctrl+V    ·    Тяните выделение ↕".into();
        }
    }
}

impl Live {
    pub(super) fn select_curve(
        &mut self,
        route: &str,
        key: &Endpoint,
        scale: Scale,
        e: &MouseDownEvent,
    ) {
        let end = self.state.as_ref().map_or(0, |s| s.snap.session.end);
        let mut first = self
            .snap_pointer(scale, e.position.x, e.modifiers.alt)
            .clamp(0, end);
        let mut span = self
            .edit
            .curve
            .as_ref()
            .filter(|c| c.matches(route, key))
            .and_then(|c| c.span);
        let mut lift = false;
        if let Some((a, b)) = span {
            let x = f32::from(e.position.x) - scale.left;
            if (scale.x(a) - x).abs() < 3. {
                first = b;
            } else if (scale.x(b) - x).abs() < 3. {
                first = a;
            } else if (a..b).contains(&first) {
                lift = true;
            } else {
                span = None;
            }
        }
        self.gesture = Some(Gesture::CurveSpan(Box::new(Sweep {
            target: Selection {
                route: route.into(),
                key: key.clone(),
                span,
            },
            first,
            origin: e.position,
            scale,
            bypass: e.modifiers.alt,
            lift,
            delta: 0.,
        })));
    }
    pub(super) fn curve_span(&self, route: &str, key: &Endpoint) -> Option<((i64, i64), f64)> {
        let (selection, delta) = if let Some(Gesture::CurveSpan(s)) = &self.gesture {
            (&s.target, s.delta)
        } else {
            (self.edit.curve.as_ref()?, 0.)
        };
        selection
            .matches(route, key)
            .then_some((selection.span?, delta))
    }
    pub(super) fn curve_command(&mut self, mode: &str, at: Option<i64>) -> bool {
        let Some(target) = &self.edit.curve else {
            return false;
        };
        let Some(state) = self.state.as_ref() else {
            return true;
        };
        if self.gesture.is_some() {
            return true;
        }
        if self.selected != target.route || !self.shown_lanes(&target.route).contains(&target.key) {
            self.edit.curve = None;
            self.status = "Полоса автоматизации скрыта".into();
            return true;
        }
        let t = at
            .unwrap_or_else(|| self.edit_point(state))
            .clamp(0, state.snap.session.end);
        if let Some(cmd) = target.edit(mode, t, 0.) {
            self.send(cmd);
        } else {
            self.status = "Выберите участок автоматизации инструментом R".into();
        }
        true
    }
}
