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

// A point may be between two physical pixels, or grabbed a few pixels
// off centre. Apply pointer displacement in samples before snapping.
impl Scale {
    pub(super) fn drag_curve_sample(
        self,
        sample: i64,
        from: i64,
        to: Pixels,
        magnet: Option<rulers::Magnet>,
    ) -> i64 {
        // The press belongs to the original viewport. A subsequent pan
        // changes the time under the pointer even at the same screen x.
        let delta = self.time(to) - from;
        if delta == 0 {
            return sample;
        }
        let at = sample + delta;
        magnet.map_or(at, |m| m.snap(at, self))
    }
}

fn edge(scale: Scale, x: Pixels, (a, b): (i64, i64)) -> Option<(i64, i64)> {
    let x = f32::from(x) - scale.left;
    // A clipped border is not a handle. Test visibility in samples:
    // neighbouring samples can round to the same pixel at low zoom.
    let end = scale.start.saturating_add(scale.span);
    if b <= scale.start || a >= end || a >= b {
        return None;
    }
    let distance = |sample| {
        if (scale.start..=end).contains(&sample) {
            (scale.x(sample) - x).abs()
        } else {
            f32::INFINITY
        }
    };
    let (left, right) = (distance(a), distance(b));
    // Hit areas overlap at low zoom. Keep the farther endpoint fixed.
    (left.min(right) < 3.).then_some(if left <= right { (a, b) } else { (b, a) })
}

fn lift_delta(dy: f32, height: f32) -> f64 {
    if dy.abs() < 1.5 {
        return 0.;
    }
    let travel = fx_lane::y(0., height) - fx_lane::y(1., height);
    f64::from(dy / travel).clamp(-1., 1.)
}

// Two fixed ends and two distinct inner knots. Only a ramp needs
// this much room. A single-sample step or time selection remains legal.
pub(super) fn ramp_fits((a, b): (i64, i64)) -> bool {
    a >= 0 && b.saturating_sub(a) >= 3
}

// Audio-domain projection of edit_fx_lane in tools/lab/engine/fx_automation.inc.h.
// The two innermost knots must be distinct even when the ramps meet.
pub(super) fn preview_range(
    points: &mut Vec<(i64, f64)>,
    (a, b): (i64, i64),
    ms: usize,
    rate: u32,
    value: f64,
    step: bool,
    base: f64,
) {
    if !ramp_fits((a, b)) {
        return;
    }
    let ramp = ((ms as i64 * i64::from(rate) + 500) / 1000).max(1);
    let (left, right) = if b - a > 2 * ramp {
        (a + ramp, b - ramp)
    } else {
        let middle = a + (b - a) / 2;
        (middle, middle + 1)
    };
    let entry = fx_lane::eval(points, a, step, base);
    let exit = fx_lane::eval(points, b, step, base);
    let lo = points.partition_point(|p| p.0 < a);
    let hi = points.partition_point(|p| p.0 <= b);
    points.splice(
        lo..hi,
        [(a, entry), (left, value), (right, value), (b, exit)],
    );
}

#[derive(Clone, Copy)]
enum Handle {
    Select,
    Edge(i64),
    Lift(f32),
}

pub(super) struct Sweep {
    target: Selection,
    first: i64,
    origin: Point<Pixels>,
    press: i64,
    at: Point<Pixels>,
    scale: Scale,
    bypass: bool,
    handle: Handle,
    pub delta: f64,
}

impl Sweep {
    pub(super) fn edge_pointer(&self) -> Option<Point<Pixels>> {
        (!matches!(self.handle, Handle::Lift(_))
            && f32::from(self.at.x - self.origin.x).abs() >= 1.5)
            .then_some(self.at)
    }

    pub(super) fn pan(&mut self, start: i64) {
        self.scale.start = start;
    }

    pub fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        let Some(s) = v.state.as_ref() else { return };
        self.at = at;
        let dx = f32::from(at.x - self.origin.x);
        let dy = (f32::from(self.origin.y - at.y) * self.scale.dpi).round() / self.scale.dpi;
        if matches!(self.handle, Handle::Lift(_)) && dx.abs() > 3. && dx.abs() > dy.abs() {
            self.handle = Handle::Select;
        }
        let t = match self.handle {
            Handle::Edge(sample) => self
                .scale
                .drag_curve_sample(
                    sample,
                    self.press,
                    at.x,
                    v.views.current.timing.magnet(s, self.bypass, &v.anchors),
                )
                .clamp(0, s.snap.session.end),
            _ => v.snap_pointer(self.scale, at.x, self.bypass),
        };
        if let Handle::Lift(height) = self.handle {
            self.delta = lift_delta(dy, height);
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
                crate::tr("Автоматизация   ·   Ctrl+C / Ctrl+X / Ctrl+V   ·   ↕ уровень   ·   Shift+↔ по точке — сдвиг группы").into();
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
        let mut first = self.snap_pointer(scale, e.position.x, e.modifiers.alt);
        let mut span = self
            .edit
            .curve
            .as_ref()
            .filter(|c| c.matches(route, key))
            .and_then(|c| c.span);
        let mut handle = Handle::Select;
        if let Some((a, b)) = span {
            let x = f32::from(e.position.x) - scale.left;
            if let Some((moving, fixed)) = edge(scale, e.position.x, (a, b)) {
                first = fixed;
                handle = Handle::Edge(moving);
            } else if (scale.x(a)..scale.x(b)).contains(&x) {
                // A nearby grid line outside the span must not steal a lift.
                handle = Handle::Lift(self.views.tracks.fx_height(route, key));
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
            press: scale.time(e.position.x),
            at: e.position,
            scale,
            bypass: e.modifiers.alt,
            handle,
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
            self.status = crate::tr("Полоса автоматизации скрыта").into();
            return true;
        }
        let t = at
            .unwrap_or_else(|| self.edit_point(state))
            .clamp(0, state.snap.session.end);
        if let Some(cmd) = target.edit(mode, t, 0.) {
            self.send(cmd);
        } else {
            self.status = crate::tr("Выберите участок автоматизации инструментом R").into();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn clipped_selection_edges_do_not_steal_the_visible_handle() {
        let scale = Scale {
            dpi: 2.,
            start: 100,
            span: 200,
            width: 200.,
            left: 10.,
        };
        assert_eq!(edge(scale, px(10.), (50, 99)), None);
        assert_eq!(edge(scale, px(210.), (301, 350)), None);
        assert_eq!(edge(scale, px(10.), (99, 102)), Some((102, 99)));
        assert_eq!(edge(scale, px(210.), (298, 301)), Some((298, 301)));
        assert_eq!(edge(scale, px(10.), (100, 301)), Some((100, 301)));
        assert_eq!(edge(scale, px(210.), (99, 300)), Some((300, 99)));
        let wide = Scale {
            span: 51_840_000_000,
            ..scale
        };
        let end = wide.start + wide.span;
        assert_eq!(wide.x(end), wide.x(end + 1));
        assert_eq!(edge(wide, px(210.), (100, end + 1)), None);
    }

    #[::core::prelude::v1::test]
    fn degenerate_ramps_do_not_replace_a_one_sample_step() {
        let original = [(0, 0.), (9, 0.), (10, 1.), (11, 0.), (12, 0.5)];
        for range in [(-1, 4), (11, 9), (9, 9), (9, 10), (9, 11)] {
            assert!(!ramp_fits(range));
            let mut points = original.to_vec();
            preview_range(&mut points, range, 5, 48_000, 0.25, true, 0.);
            assert_eq!(points, original);
        }
        assert!(ramp_fits((9, 12)));
    }

    #[::core::prelude::v1::test]
    fn short_ranges_match_native_midpoint_and_leave_neighbours_alone() {
        let a = 51_840_000_000;
        for (width, inside) in [(3, [1, 2]), (4, [2, 3]), (5, [2, 3]), (6, [3, 4])] {
            let b = a + width;
            let mut points = vec![
                (a - 1, 0.125),
                (a, 0.25),
                (a + 1, 1.),
                (b, 0.75),
                (b + 1, 0.875),
            ];
            preview_range(&mut points, (a, b), 10, 48_000, 0.5, false, 0.);
            assert_eq!(
                points,
                [
                    (a - 1, 0.125),
                    (a, 0.25),
                    (a + inside[0], 0.5),
                    (a + inside[1], 0.5),
                    (b, 0.75),
                    (b + 1, 0.875),
                ]
            );
        }
    }

    #[::core::prelude::v1::test]
    fn range_rounds_half_samples_and_evaluates_both_edges_before_replacement() {
        let original = [(0, 0.), (512, 1.), (1024, 0.)];
        let mut points = original.to_vec();
        preview_range(&mut points, (256, 896), 5, 44_100, 0.125, false, 0.);
        assert_eq!(
            points,
            [
                (0, 0.),
                (256, 0.5),
                (477, 0.125),
                (675, 0.125),
                (896, 0.25),
                (1024, 0.),
            ]
        );
        let mut step = original.to_vec();
        preview_range(&mut step, (256, 896), 0, 48_000, 0.5, true, 0.);
        assert_eq!(
            step,
            [
                (0, 0.),
                (256, 0.),
                (257, 0.5),
                (895, 0.5),
                (896, 1.),
                (1024, 0.),
            ]
        );
        preview_range(&mut step, (0, 2), 0, 48_000, 0., true, 0.);
        assert_eq!(step[1], (256, 0.));
    }

    #[::core::prelude::v1::test]
    fn lift_tracks_the_drawn_lane_height() {
        for h in [fx_lane::H, 190., 768.] {
            let dy = fx_lane::y(0.25, h) - fx_lane::y(0.75, h);
            assert_eq!(lift_delta(dy, h), 0.5);
            assert_eq!(lift_delta(-dy, h), -0.5);
            assert_eq!(lift_delta(1., h), 0.);
            assert_eq!(lift_delta(h, h), 1.);
        }
        assert_eq!(lift_delta(4., fx_lane::H), f64::from(4_f32 / 51.5));
    }

    #[::core::prelude::v1::test]
    fn overlapping_handles_keep_the_far_edge_at_sample_zoom() {
        let scale = Scale {
            dpi: 2.,
            start: 51_840_000_000,
            span: 512,
            width: 1024.,
            left: 80.,
        };
        let a = scale.start + 4;
        let b = a + 1;
        assert_eq!(edge(scale, px(88.5), (a, b)), Some((a, b)));
        assert_eq!(edge(scale, px(90.), (a, b)), Some((b, a)));
        assert_eq!(edge(scale, px(94.), (a, b)), None);
    }

    #[::core::prelude::v1::test]
    fn grab_preserves_subpixel_sample_and_snaps_after_displacement() {
        let scale = Scale {
            dpi: 1.25,
            start: 51_840_000_000,
            span: 100_000,
            width: 1000.,
            left: 80.,
        };
        let sample = scale.start + 10017;
        let grid = || Some(rulers::Magnet::Points(Arc::from([sample + 179])));
        let from = scale.time(px(181.6));
        assert_eq!(
            scale.drag_curve_sample(sample, from, px(181.7), grid()),
            sample
        );
        assert_eq!(
            scale.drag_curve_sample(sample, from, px(183.2), None),
            sample + 160
        );
        assert_eq!(
            scale.drag_curve_sample(sample, from, px(183.2), grid()),
            sample + 179
        );
        assert_eq!(
            scale.drag_curve_sample(sample, from, px(180.), None),
            sample - 160
        );

        let origin = super::point(px(181.6), px(18.));
        let mut sweep = super::Sweep {
            target: super::Selection {
                route: "track".into(),
                key: super::Endpoint {
                    slot: "fx".into(),
                    index: 1,
                },
                span: Some((sample, sample + 1_000)),
            },
            first: sample + 1_000,
            origin,
            press: from,
            at: origin,
            scale,
            bypass: false,
            handle: super::Handle::Edge(sample),
            delta: 0.,
        };
        assert!(sweep.edge_pointer().is_none());
        sweep.at.y = px(50.);
        assert!(sweep.edge_pointer().is_none());
        sweep.at.x = px(1081.);
        assert_eq!(sweep.edge_pointer(), Some(sweep.at));
        sweep.handle = super::Handle::Lift(80.);
        assert!(sweep.edge_pointer().is_none());
        sweep.handle = super::Handle::Select;
        assert_eq!(sweep.edge_pointer(), Some(sweep.at));
        sweep.handle = super::Handle::Edge(sample);
        sweep.pan(scale.start + 179);
        assert_eq!(sweep.first, sample + 1_000);
        assert_eq!(
            sweep
                .scale
                .drag_curve_sample(sample, sweep.press, origin.x, None),
            sample + 179
        );
        sweep.pan(scale.start - 321);
        assert_eq!(
            sweep
                .scale
                .drag_curve_sample(sample, sweep.press, origin.x, None),
            sample - 321
        );
    }
}
