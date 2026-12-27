// SPDX-License-Identifier: GPL-3.0-or-later
//! Automation in sample coordinates. Display projections sample each integer
//! position exactly. Audio reads use the prepared timeline in superclock ticks
//! and explicitly name both ends of a block, including its endpoint law.
//! Interpolation ported from Ardour 22ed8656c2533e325322ff11831448e5123e0d4b,
//! libs/evoral/Curve.cc and libs/pbd/pbd/control_math.h (GPL-2.0-or-later).
//! Copyright (C) 2008-2013 Paul Davis <paul@linuxaudiosystems.com>
//! Copyright (C) 2008-2016 David Robillard <d@drobilla.net>
//! Copyright (C) 2010-2012 Carl Hetherington <carl@carlh.net>
//! Copyright (C) 2012-2019 Robin Gareus <robin@gareus.org>
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/evoral/Curve.cc#L52-L165>
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/pbd/control_math.h#L27-L122>
use serde::{Deserialize, Serialize};
mod sample_clock;
mod vector;
pub(crate) use sample_clock::SampleClock;
pub(crate) use vector::MAX_TICK;
pub use vector::PreparedCurve;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Curve {
    pub points: Vec<(i64, f64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knots: Vec<f64>,
    pub mode: String,
    pub upper: f64,
}

pub fn position(g: f64) -> f64 {
    if g <= 0. {
        0.
    } else {
        ((6. * g.log2() + 192.) / 198.).max(0.).powi(8)
    }
}
pub fn gain(pos: f64) -> f64 {
    if pos <= 0. {
        0.
    } else {
        ((pos.powf(0.125) * 198. - 192.) / 6.).exp2()
    }
}

impl Curve {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
    /// Last time coordinate in samples, not the number of knots.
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
    pub fn after(&self, t: i64) -> usize {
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
    pub fn multiply(&self, mut t: i64, mut gains: &mut [f64]) {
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

impl Curve {
    pub fn same(&self, other: &Self, region: bool) -> bool {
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
impl Curve {
    // At a sample, linear, step and gain interpolation use the two adjacent
    // events. A monotone spline also uses one neighbour on each side for its
    // tangents. Keep those, including fractional knots and endpoint status.
    pub fn same_window(&self, other: &Self, a: i64, b: i64) -> bool {
        if a >= b || std::ptr::eq(self, other) {
            return true;
        }
        if self.mode != other.mode || self.upper != other.upper {
            return false;
        }
        if [self, other]
            .into_iter()
            .any(|c| !c.knots.is_empty() && c.knots.len() != c.points.len())
        {
            return self == other;
        }
        let pad = if self.mode == "spline" { 2 } else { 1 };
        let window = |c: &Self| {
            let first = c.after(a);
            let start = first.saturating_sub(pad);
            let end = (c.after(b - 1) + pad).min(c.points.len());
            (first - start, start..end)
        };
        let (ix, r) = window(self);
        let (iy, s) = window(other);
        ix == iy
            && self.points[r.clone()] == other.points[s.clone()]
            && (self.knots.is_empty() && other.knots.is_empty()
                || !self.knots.is_empty()
                    && !other.knots.is_empty()
                    && self.knots[r] == other.knots[s])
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
