// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-03/04/05. Immutable native control data shared by the UI and PCM worker.
//! Interpolation ported from Ardour 22ed8656c2533e325322ff11831448e5123e0d4b,
//! libs/evoral/Curve.cc and libs/pbd/pbd/control_math.h (GPL-2.0-or-later).
//! Copyright (C) 2008-2013 Paul Davis <paul@linuxaudiosystems.com>
//! Copyright (C) 2008-2016 David Robillard <d@drobilla.net>
//! Copyright (C) 2010-2012 Carl Hetherington <carl@carlh.net>
//! Copyright (C) 2012-2019 Robin Gareus <robin@gareus.org>
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/evoral/Curve.cc#L52-L165>
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/pbd/control_math.h#L27-L122>
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(super) struct Curve {
    pub points: Vec<(i64, f64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knots: Vec<f64>,
    pub mode: String,
    pub upper: f64,
}

pub(super) fn position(g: f64) -> f64 {
    if g <= 0. {
        0.
    } else {
        ((6. * g.log2() + 192.) / 198.).max(0.).powi(8)
    }
}
pub(super) fn gain(pos: f64) -> f64 {
    if pos <= 0. {
        0.
    } else {
        ((pos.powf(0.125) * 198. - 192.) / 6.).exp2()
    }
}

impl Curve {
    pub fn len(&self) -> i64 {
        self.points.last().map_or(0, |p| p.0)
    }
    pub fn x(&self, i: usize) -> f64 {
        self.knots
            .get(i)
            .copied()
            .unwrap_or(self.points[i].0 as f64)
    }
    fn slope(&self, i: usize) -> f64 {
        (self.points[i + 1].1 - self.points[i].1) / (self.x(i + 1) - self.x(i)).max(f64::EPSILON)
    }
    fn inner(&self, i: usize) -> f64 {
        let (a, b) = (self.slope(i - 1), self.slope(i));
        if a * b <= 0. {
            0.
        } else {
            2. * a * b / (a + b)
        }
    }
    fn derivative(&self, i: usize) -> f64 {
        if i == 0 {
            (3. * self.slope(0) - self.inner(1)) / 2.
        } else if i + 1 == self.points.len() {
            (3. * self.slope(i - 1) - self.inner(i - 1)) / 2.
        } else {
            self.inner(i)
        }
    }
    pub(super) fn after(&self, t: i64) -> usize {
        if self.knots.len() == self.points.len() {
            self.knots.partition_point(|&x| x <= t as f64)
        } else {
            self.points.partition_point(|p| p.0 <= t)
        }
    }

    fn span(&self, i: usize) -> Span {
        if i == 0 {
            return Span::constant(self.points.first().map_or(1., |p| p.1));
        }
        let a = self.points[i - 1].1;
        let Some(&(_, b)) = self.points.get(i) else {
            return Span::constant(a);
        };
        if a == b || self.mode == "step" {
            return Span::constant(a);
        }
        let x = self.x(i - 1);
        let h = self.x(i) - x;
        let law = match self.mode.as_str() {
            "log" if a > 0. && b > 0. => Law::Log(b / a),
            "gain" if self.upper > 0. => {
                let p = position((a + 1e-7) * 2. / self.upper);
                let q = position((b + 1e-7) * 2. / self.upper);
                Law::Fader(p, q - p, self.upper)
            }
            "spline" if self.points.len() > 2 => {
                let d = self.derivative(i - 1) * h;
                let e = self.derivative(i) * h;
                Law::Spline(d, 3. * (b - a) - 2. * d - e, 2. * (a - b) + d + e)
            }
            _ => Law::Linear(b - a),
        };
        Span { a, x, h, law }
    }

    pub fn at(&self, t: i64) -> f64 {
        self.span(self.after(t)).at(t)
    }

    // The display worker visits samples in order. Resolve control points and
    // interpolation coefficients once per run, including coincident events.
    pub(super) fn multiply(&self, mut t: i64, mut gains: &mut [f64]) {
        while !gains.is_empty() {
            let i = self.after(t);
            let take = if let Some(point) = self.points.get(i) {
                let end = if self.knots.len() == self.points.len() {
                    self.knots[i].ceil() as i64
                } else {
                    point.0
                };
                (end.saturating_sub(t).max(1) as usize).min(gains.len())
            } else {
                gains.len()
            };
            let span = self.span(i);
            let (run, rest) = gains.split_at_mut(take);
            if let Law::Hold = span.law {
                if span.a != 1. {
                    for g in run {
                        *g *= span.a;
                    }
                }
            } else {
                for (j, g) in run.iter_mut().enumerate() {
                    *g *= span.at(t + j as i64);
                }
            }
            gains = rest;
            t += take as i64;
        }
    }
}

enum Law {
    Hold,
    Linear(f64),
    Log(f64),
    Fader(f64, f64, f64),
    Spline(f64, f64, f64),
}
struct Span {
    a: f64,
    x: f64,
    h: f64,
    law: Law,
}
impl Span {
    fn constant(a: f64) -> Self {
        Self {
            a,
            x: 0.,
            h: 1.,
            law: Law::Hold,
        }
    }
    fn at(&self, t: i64) -> f64 {
        // Do not round-trip gain through the almost-zero fader floor at knots.
        if t as f64 == self.x {
            return self.a;
        }
        let f = (t as f64 - self.x) / self.h;
        match self.law {
            Law::Hold => self.a,
            Law::Linear(delta) => self.a + delta * f,
            Law::Log(ratio) => self.a * ratio.powf(f),
            Law::Fader(p, delta, upper) => gain(p + f * delta) * upper * 0.5,
            Law::Spline(d, e, k) => self.a + f * (d + f * (e + f * k)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shape {
    pub name: String,
    pub tags: String,
    pub rgroup: u64,
    pub effects: usize,
    pub sources: Vec<String>,
    pub locked: bool,
    pub position_locked: bool,
    pub sync: Option<i64>,
    pub limit: i64,
    pub layer: u32,
    pub opaque: bool,
    pub inverse: [Option<Arc<Curve>>; 2],
    pub fade_in: Arc<Curve>,
    pub fade_out: Arc<Curve>,
    pub env: Arc<Curve>,
    pub in_on: bool,
    pub out_on: bool,
    pub enabled: bool,
    pub fades: bool,
    pub show_fades: bool,
    pub fader: Option<(i64, Arc<Curve>)>,
    // View-only automation projected in absolute project samples, including a drag.
    pub trim: Option<(i64, Arc<Curve>)>,
}
impl Shape {
    pub fn fade_handles(&self) -> bool {
        self.fades && self.show_fades
    }
    pub fn snapshot(&self, r: &AudioRegion) -> Value {
        json!({"region":r.id,"track":r.track_id,"start":r.start,"length":r.length,"offset":r.offset,
            "gain":r.gain,"muted":r.muted,"name":self.name,"tags":self.tags,"rgroup":self.rgroup,"effects":self.effects,"sources":self.sources,"locked":self.locked,
            "position_locked":self.position_locked,"sync":self.sync,"layer":self.layer,"opaque":self.opaque,"inverse_in":self.inverse[0].as_deref(),"inverse_out":self.inverse[1].as_deref(),
            "limit":self.limit,"fade_in":self.fade_in.as_ref(),"fade_out":self.fade_out.as_ref(),
            "env":self.env.as_ref(),"in_on":self.in_on,"out_on":self.out_on,"enabled":self.enabled,"fades":self.fades,"show_fades":self.show_fades})
    }
    pub fn affects(&self, start: i64, end: i64, len: i64) -> bool {
        self.fader.is_some()
            || self.trim.is_some()
            || self.enabled
            || self.fades
                && ((self.in_on && start < self.fade_in.len())
                    || (self.out_on && end > len - self.fade_out.len()))
    }
    #[cfg(test)]
    pub fn factor(&self, t: i64, len: i64) -> f32 {
        let mut v = if self.enabled { self.env.at(t) } else { 1. };
        if self.fades {
            if self.in_on && t < self.fade_in.len() {
                v *= self.fade_in.at(t);
            }
            if self.out_on && t >= len - self.fade_out.len() {
                v *= self.fade_out.at(t - (len - self.fade_out.len()));
            }
        }
        if let Some((start, trim)) = &self.trim {
            v *= trim.at(*start + t);
        }
        if let Some((start, fader)) = &self.fader {
            v *= fader.at(*start + t);
        }
        v as f32
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lane {
    pub curve: Arc<Curve>,
    pub enabled: bool,
    pub editable: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(super) struct Parent {
    pub id: String,
    pub name: String,
    pub tags: String,
    pub captured_for: String,
    pub channels: u32,
    pub sources: Vec<String>,
    pub length: i64,
}
#[derive(Default, PartialEq)]
pub(super) struct Map {
    pub parents: Vec<Parent>,
    pub rendered: HashMap<String, String>,
    pub lanes: HashMap<String, Lane>,
    regions: HashMap<String, Arc<Shape>>,
}
impl std::ops::Deref for Map {
    type Target = HashMap<String, Arc<Shape>>;
    fn deref(&self) -> &Self::Target {
        &self.regions
    }
}
pub(super) fn load(engine: &mut Engine, v: &engine::Version) -> DawResult<Arc<Map>> {
    #[derive(Deserialize)]
    struct Row {
        track: String,
        start: i64,
        id: String,
        name: String,
        tags: String,
        #[serde(default)]
        rgroup: u64,
        effects: usize,
        limit: i64,
        sources: Vec<String>,
        locked: bool,
        #[serde(default)]
        position_locked: bool,
        sync: Option<i64>,
        layer: u32,
        opaque: bool,
        inverse_in: Option<usize>,
        inverse_out: Option<usize>,
        fade_in: usize,
        fade_out: usize,
        env: usize,
        in_on: bool,
        out_on: bool,
        enabled: bool,
    }
    #[derive(Deserialize)]
    struct LaneData {
        track: String,
        curve: usize,
        enabled: bool,
        editable: bool,
    }
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        rendered: HashMap<String, String>,
        lanes: Vec<LaneData>,
        rows: Vec<Row>,
        curves: Vec<Curve>,
        fades: bool,
        #[serde(default)]
        show_fades: Option<bool>,
        more: bool,
    }
    let mut map = Map::default();
    let mut first = 0;
    loop {
        let page: Page = serde_json::from_value(engine.clip_shapes(v, first)?)?;
        if page.more && page.rows.is_empty() {
            return Err("Пустая страница регионов".into());
        }
        first += page.rows.len();
        map.rendered.extend(page.rendered);
        let data: Vec<_> = page.curves.into_iter().map(Arc::new).collect();
        let get = |i: usize| data.get(i).cloned().ok_or("Отсутствует кривая региона");
        for lane in page.lanes {
            map.lanes.insert(
                lane.track,
                Lane {
                    curve: get(lane.curve)?,
                    enabled: lane.enabled,
                    editable: lane.editable,
                },
            );
        }
        for r in page.rows {
            map.regions.insert(
                r.id,
                Arc::new(Shape {
                    name: r.name,
                    tags: r.tags,
                    rgroup: r.rgroup,
                    effects: r.effects,
                    limit: r.limit,
                    sources: r.sources,
                    locked: r.locked,
                    position_locked: r.position_locked,
                    sync: r.sync,
                    layer: r.layer,
                    opaque: r.opaque,
                    inverse: [
                        r.inverse_in.map(get).transpose()?,
                        r.inverse_out.map(get).transpose()?,
                    ],
                    fade_in: get(r.fade_in)?,
                    fade_out: get(r.fade_out)?,
                    env: get(r.env)?,
                    in_on: r.in_on,
                    out_on: r.out_on,
                    enabled: r.enabled,
                    fades: page.fades,
                    show_fades: page.show_fades.unwrap_or(true),
                    trim: None,
                    fader: map
                        .lanes
                        .get(&r.track)
                        .filter(|l| l.enabled && !l.curve.points.is_empty())
                        .map(|l| (r.start, l.curve.clone())),
                }),
            );
        }
        if !page.more {
            break;
        }
    }
    #[derive(Deserialize)]
    struct Sources {
        rows: Vec<Parent>,
        more: bool,
    }
    loop {
        let page: Sources = serde_json::from_value(engine.source_page(v, map.parents.len())?)?;
        if page.more && page.rows.is_empty() {
            return Err("Пустая страница источников".into());
        }
        map.parents.extend(page.rows);
        if !page.more {
            return Ok(Arc::new(map));
        }
    }
}
impl Curve {
    fn same(&self, other: &Self, region: bool) -> bool {
        if self.mode != other.mode || self.points.len() != other.points.len() {
            return false;
        }
        self.points
            .iter()
            .zip(&other.points)
            .enumerate()
            .all(|(i, (&(a, g), &(b, h)))| {
                // A reloaded AudioRegion can terminate at length-1 rather than length.
                (a == b || region && i + 1 == self.points.len() && a.abs_diff(b) == 1)
                    && (g - h).abs() < 1e-6
            })
    }
}
impl Map {
    pub fn verify(&self, other: &Self) -> DawResult<()> {
        for (id, a) in &self.lanes {
            if !other
                .lanes
                .get(id)
                .is_some_and(|b| a.enabled == b.enabled && a.curve.same(&b.curve, false))
            {
                return Err(format!("Не совпадает автоматизация фейдера {id}").into());
            }
        }
        for (id, a) in &self.regions {
            let b = other.get(id).ok_or("Нет региона после открытия")?;
            if a.in_on != b.in_on
                || a.out_on != b.out_on
                || a.enabled != b.enabled
                || a.fades != b.fades
                || a.show_fades != b.show_fades
            {
                return Err(
                    format!("Не совпадает включение фейдов или огибающей региона {id}").into(),
                );
            }
            for (field, left, right, env) in [
                ("начальный фейд", &a.fade_in, &b.fade_in, false),
                ("конечный фейд", &a.fade_out, &b.fade_out, false),
                ("огибающая", &a.env, &b.env, true),
            ] {
                if !left.same(right, env) {
                    return Err(format!("Не совпадает {field} региона {id}. Точек до сохранения {}, после открытия {}",left.points.len(),right.points.len()).into());
                }
            }
        }
        Ok(())
    }
}
impl Curve {
    // Preview the four guards of gtk2_ardour/dub_gain.h. The owner returns
    // authoritative values before the edited playlist is published.
    pub fn lift(&self, a: i64, b: i64, ramp: i64, db: f64, limit: i64) -> Self {
        let r = ramp.max(1).min((b - a) / 2);
        let mut out = self.clone();
        out.knots.clear();
        if r == 0 {
            return out;
        }
        for t in [a, a + r, b - r, b] {
            let t = t.clamp(0, limit);
            if let Err(i) = out.points.binary_search_by_key(&t, |p| p.0) {
                out.points.insert(i, (t, self.at(t)));
            }
        }
        for (t, v) in &mut out.points {
            if a < *t && *t < b {
                let weight = (*t - a).min(b - *t).min(r) as f64 / r as f64;
                *v = (*v * 10f64.powf(db * weight / 20.)).min(self.upper);
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_range_keeps_edges_and_a_one_sample_attack() {
        let c = Curve {
            knots: vec![],
            points: vec![(0, 1.), (12, 0.5), (80, 1.)],
            upper: 2.,
            mode: "gain".into(),
        };
        let result = c.lift(10, 14, 1000, 20. * 2f64.log10(), 80);
        assert_eq!(result.points.len(), 5);
        assert_eq!((result.at(10), result.at(14)), (c.at(10), c.at(14)));
        assert_eq!(result.at(12), 1.);
        let short = c.lift(20, 22, 0, -12., 80);
        assert_eq!(short.at(20), c.at(20));
        assert!(short.at(21) < 0.3 * c.at(21));
        assert_eq!(short.at(22), c.at(22));
    }
    #[test]
    fn short_fade_retains_fractional_knots() {
        // A straight slope expressed as three curved knots. Snapping the
        // middle one to either adjacent sample must fail this test.
        let c = Curve {
            points: vec![(0, 0.), (1, 1.5 / 64.), (64, 1.)],
            knots: vec![0., 1.5, 64.],
            mode: "spline".into(),
            upper: 2.,
        };
        for n in 0..=64 {
            assert!((c.at(n) - n as f64 / 64.).abs() < 1e-10);
        }
    }
    #[test]
    fn nonlinear_fade_is_monotone_and_stops_at_breakpoints() {
        let c = Curve {
            knots: vec![],
            points: vec![(0, 0.), (51, 0.81), (64, 1.), (90, 0.9)],
            mode: "spline".into(),
            upper: 2.,
        };
        assert_eq!(c.at(-1), 0.);
        assert_eq!(c.at(51), 0.81);
        assert_eq!(c.at(64), 1.);
        assert_eq!(c.at(91), 0.9);
        assert!((1..=64).all(|n| c.at(n) >= c.at(n - 1)));
        for x in [0., 1e-6, 0.2, 0.8, 1., 1.4, 2.] {
            assert!((gain(position(x)) - x).abs() < 1e-12);
        }
    }
}
