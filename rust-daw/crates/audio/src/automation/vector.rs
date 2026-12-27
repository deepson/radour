// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio-domain implementation of Ardour's Evoral::Curve::_get_vector,
//! solve and multipoint_eval (libs/evoral/Curve.cc, GPL-2.0-or-later).
//! Copyright (C) 2008-2013 Paul Davis, 2008-2016 David Robillard,
//! 2010-2012 Carl Hetherington, 2012-2019 Robin Gareus.
//! Preserve the operation order of the native float conversion. In particular,
//! a vector read includes its end position and is not N point samples at
//! start..start+N. Splitting a native read can therefore change the result.

use super::Curve;

mod local_spline;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Linear,
    Log,
    Gain,
    Step,
    Spline,
    LocalSpline,
}
#[derive(Clone, Copy, Debug)]
struct Knot {
    x: f64,
    y: f64,
    // Native absolute coefficients or explicit local Bézier controls
    // for the interval ending here, preserving fractional-sample knots.
    poly: [f64; 4],
}
/// Prepared audio-domain automation with Evoral's inclusive vector law.
/// The native absolute cubic can lose precision for closely spaced events
/// far into a session. Validate the output range before using it as gain.
#[derive(Clone, Debug)]
pub struct PreparedCurve {
    mode: Mode,
    default: f32,
    upper: f64,
    knots: Vec<Knot>,
}
pub(crate) const MAX_TICK: i64 = (1_i64 << 53) - 1;

fn tangent(a: Knot, b: Knot, c: Knot) -> f64 {
    if a.y == b.y || b.y == c.y {
        return 0.;
    }
    let u = (c.x - b.x) / (c.y - b.y);
    let v = (b.x - a.x) / (b.y - a.y);
    if u * v < 0. { 0. } else { 2. / (u + v) }
}

fn solve(p: &mut [Knot], local: bool) {
    let n = p.len();
    let mut left =
        (3. * (p[1].y - p[0].y)) / (2. * (p[1].x - p[0].x)) - tangent(p[0], p[1], p[2]) * 0.5;
    for i in 1..n {
        let (a, b) = (p[i - 1], p[i]);
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let right = if i + 1 == n {
            3. * dy / (2. * dx) - left * 0.5
        } else {
            tangent(a, b, p[i + 1])
        };
        if local {
            p[i].poly = local_spline::controls(a.y, b.y, dx, left, right);
            left = right;
            continue;
        }
        // Match the operation groups in the x86-64 Waf build of
        // Evoral::Curve::solve (-ffast-math). Adjacent knots can lose
        // many digits to cancellation when evaluated in absolute ticks.
        // The left derivative divides directly, the right uses 1/dx.
        let dx2 = dx * dx;
        let inv_dx = dx.recip();
        let bend = 6. * dy / dx2;
        let dl = -2. * (right + 2. * left) / dx + bend;
        let dr = (2. * inv_dx) * (2. * right + left) - bend;
        let d = (dr - dl) * (1. / 6.) / dx;
        let c = (b.x * dl - a.x * dr) * 0.5 / dx;
        let (x2, y2) = (a.x * a.x, b.x * b.x);
        let (x3, y3) = (x2 * a.x, y2 * b.x);
        let slope = (dy + (c * (x2 - y2) + d * (x3 - y3))) * inv_dx;
        p[i].poly = [a.y - slope * a.x - (c * x2 + d * x3), slope, c, d];
        left = right;
    }
}

fn gain_at(a: f64, b: f64, f: f64, upper: f64) -> f64 {
    // pbd/control_math.h: the native gain interpolator adds -140 dB
    // before mapping to fader position, including two-point endpoints.
    const EPS: f64 = 1e-7;
    let (a, b) = (a + EPS, b + EPS);
    if (b - a).abs() < EPS {
        return b;
    }
    let pos =
        |x: f64| ((6. * (x * 2. / upper).ln() / std::f64::consts::LN_2 + 192.) / 198.).powi(8);
    let left = pos(a);
    let value = left + f * (pos(b) - left);
    if value == 0. {
        0.
    } else {
        ((value.powf(0.125) * 198. - 192.) / 6. * std::f64::consts::LN_2).exp() * upper / 2.
    }
}
impl PreparedCurve {
    /// Prepare a snapshot off the audio thread. Use the actual number of
    /// superclock ticks per sample supplied by the session.
    pub fn new(curve: &Curve, ticks_per_sample: i64, default: f32) -> Result<Self, &'static str> {
        let mode = match curve.mode.as_str() {
            "linear" => Mode::Linear,
            "spline" => Mode::Spline,
            "gain" => Mode::Gain,
            "step" => Mode::Step,
            "log" => Mode::Log,
            _ => return Err("unknown interpolation"),
        };
        Self::prepare(curve, ticks_per_sample, default, mode)
    }

    fn prepare(
        curve: &Curve,
        ticks_per_sample: i64,
        default: f32,
        mode: Mode,
    ) -> Result<Self, &'static str> {
        if ticks_per_sample <= 0
            || !default.is_finite()
            || !curve.upper.is_finite()
            || mode == Mode::Gain && curve.upper <= 0.
            || !curve.knots.is_empty() && curve.knots.len() != curve.points.len()
        {
            return Err("invalid control descriptor");
        }
        let mut knots = Vec::<Knot>::with_capacity(curve.points.len());
        for (i, &(_, y)) in curve.points.iter().enumerate() {
            let x = (curve.x(i) * ticks_per_sample as f64).round();
            if !x.is_finite()
                || !(0.0..=MAX_TICK as f64).contains(&x)
                || knots.last().is_some_and(|p| x <= p.x)
                || !(y as f32).is_finite()
                || mode == Mode::Log && y <= 0.
                || mode == Mode::Gain && y < 0.
            {
                return Err("invalid audio knot");
            }
            knots.push(Knot {
                x,
                y,
                poly: [0.; 4],
            });
        }
        if matches!(mode, Mode::Spline | Mode::LocalSpline) && knots.len() > 2 {
            solve(&mut knots, mode == Mode::LocalSpline);
        }
        Ok(Self {
            mode,
            default,
            upper: curve.upper,
            knots,
        })
    }

    /// Fill a caller-owned vector, with no locks, allocation or shared cursor.
    /// Both positions are inclusive, in ticks. On invalid input leave output
    /// untouched. For discrete lists, the right knot takes effect at its
    /// exact position even if the previous sample was on the left plateau.
    pub fn fill(&self, start: i64, end: i64, out: &mut [f32]) -> Result<(), &'static str> {
        if start < 0 || end < start || end > MAX_TICK || out.len() > i32::MAX as usize {
            return Err("invalid audio read");
        }
        if out.is_empty() {
            return Ok(());
        }
        let p = &self.knots;
        let Some(first) = p.first() else {
            out.fill(self.default);
            return Ok(());
        };
        let last = &p[p.len() - 1];
        let (start, end) = (start as f64, end as f64);
        if p.len() == 1 || end < first.x {
            out.fill(first.y as f32);
            return Ok(());
        }
        if start > last.x {
            out.fill(last.y as f32);
            return Ok(());
        }
        let n = out.len();
        let outside = |ticks: f64| {
            if ticks <= 0. || start == end {
                0
            } else {
                (n as f64 * (ticks / (end - start))).floor() as usize
            }
        };
        let a = outside(first.x - start).min(n);
        let b = n - outside(end - last.x).min(n - a);
        out[..a].fill(first.y as f32);
        out[b..].fill(last.y as f32);
        if a == b {
            return Ok(());
        }
        let out = &mut out[a..b];
        let lo = start.max(first.x);
        let hi = end.min(last.x);
        let width = hi - lo;
        let count = (out.len() - 1) as f64;
        if p.len() == 2 && self.mode != Mode::Step {
            if self.mode == Mode::LocalSpline {
                local_spline::linear(first, last, lo, hi, out);
                return Ok(());
            }
            let (dy, dx) = (last.y - first.y, last.x - first.x);
            for (i, v) in out.iter_mut().enumerate() {
                let t = if count == 0. {
                    0.
                } else {
                    i as f64 * width / count
                };
                let f = (lo - first.x + t) / dx;
                *v = match self.mode {
                    Mode::Log => first.y * (last.y / first.y).powf(f),
                    Mode::Gain => gain_at(first.y, last.y, f, self.upper),
                    _ => first.y + dy * f,
                } as f32;
            }
            return Ok(());
        }
        if self.mode == Mode::LocalSpline {
            self.fill_points(lo, out, local_spline::clock(lo, hi, out.len()));
        } else {
            let step = if count == 0. { 0. } else { width / count };
            let mut cursor = lo;
            self.fill_points(lo, out, || {
                let x = cursor.trunc();
                cursor += step;
                x
            });
        }
        Ok(())
    }

    fn fill_points(&self, lo: f64, out: &mut [f32], mut tick: impl FnMut() -> f64) {
        let p = &self.knots;
        let mut i = p.partition_point(|k| k.x < lo);
        for dst in out {
            let x = tick();
            while i < p.len() && p[i].x < x {
                i += 1
            }
            let Some(r) = p.get(i) else {
                *dst = p[p.len() - 1].y as f32;
                continue;
            };
            if i == 0 || x == r.x {
                *dst = r.y as f32;
                continue;
            }
            let l = p[i - 1];
            if l.y == r.y {
                *dst = l.y as f32;
                continue;
            }
            let f = (x - l.x) / (r.x - l.x);
            *dst = match self.mode {
                Mode::Step => l.y,
                Mode::Gain => gain_at(l.y, r.y, f, self.upper),
                Mode::Log => l.y * (r.y / l.y).powf(f),
                Mode::Linear => l.y + (r.y - l.y) * f,
                Mode::LocalSpline => local_spline::value(r.poly, x - l.x, r.x - x),
                Mode::Spline => {
                    let [a, b, c, d] = r.poly;
                    let x2 = x * x;
                    // Compiled multipoint_eval groups even and odd powers.
                    (a + c * x2) + x * (b + d * x2)
                }
            } as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Curve, PreparedCurve};
    fn linear() -> Curve {
        Curve {
            points: vec![(0, 0.), (4, 1.)],
            knots: vec![],
            mode: "linear".into(),
            upper: 2.,
        }
    }
    #[test]
    fn read_includes_the_right_endpoint_and_pads_outside_the_curve() {
        let c = PreparedCurve::new(&linear(), 8, 1.).unwrap();
        let mut out = [0.; 8];
        c.fill(0, 64, &mut out).unwrap();
        assert_eq!(out, [0., 1. / 3., 2. / 3., 1., 1., 1., 1., 1.]);
        c.fill(8, 16, &mut out[..1]).unwrap();
        assert_eq!(out[0], 0.25);
        let prev = out;
        assert!(c.fill(12, 11, &mut out).is_err());
        assert_eq!(out, prev);
    }
    #[test]
    fn moving_a_short_ramp_does_not_change_its_bits() {
        let ticks = 10_584;
        let mut c = linear();
        c.points = vec![(0, 0.25), (368, 1.3)];
        let mut a = [0.; 256];
        let mut b = a;
        PreparedCurve::new(&c, ticks, 1.)
            .unwrap()
            .fill(0, 256 * ticks, &mut a)
            .unwrap();
        let base = 48_000 * 3_773;
        for (x, _) in &mut c.points {
            *x += base;
        }
        PreparedCurve::new(&c, ticks, 1.)
            .unwrap()
            .fill(base * ticks, (base + 256) * ticks, &mut b)
            .unwrap();
        assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits));
    }
    #[test]
    fn curved_adjacent_gain_and_trim_events_follow_waf_after_seek() {
        // MIX-02. Real Amp automation buffers from a saved 48 kHz session.
        // Each read includes both ends. The same output index on the
        // timeline thus samples a different fractional position after seek.
        const TICKS: i64 = 5880;
        let positions = [0, 503, 2497, 4095, 4096, 6171, 8192, 12345, 15020];
        let gain = [0.3125, 1.125, 0.25, 0.125, 1.625, 0.5, 0.875, 1.25, 0.375];
        let trim = [1.25, 0.9375, 1.375, 1.5, 0.25, 1.125, 0.75, 0.3125, 1.0625];
        for (values, upper, seek, edge) in [
            (gain, 2., 0.4720459_f32, 0.12487793_f32),
            (trim, 10., 1.2108154_f32, 1.5_f32),
        ] {
            let curve = Curve {
                points: positions.into_iter().zip(values).collect(),
                knots: vec![],
                mode: "spline".into(),
                upper,
            };
            let prepared = PreparedCurve::new(&curve, TICKS, 1.).unwrap();
            let mut out = [0.; 4096];
            for (start, offset, expected) in [
                (2817, 1278, seek),
                (4096, 0, values[4] as f32),
                (4089, 6, edge),
                (0, 4095, values[4] as f32),
                (2817, 1278, seek),
            ] {
                prepared
                    .fill(start * TICKS, (start + 4096) * TICKS, &mut out)
                    .unwrap();
                assert_eq!(out[offset].to_bits(), expected.to_bits(), "start {start}");
            }
        }
    }

    #[test]
    fn curved_adjacent_events_with_nonzero_tangents_match_evoral() {
        // Same segment at 44.1 kHz as the first, interior, and last span.
        // Waf Evoral::Curve::get_vector, seven inclusive tick positions.
        const TICKS: i64 = 11520;
        let points = [
            (0, 0.1),
            (4093, 0.35),
            (4095, 0.5),
            (4096, 1.125),
            (4098, 1.3),
            (4126, 1.9),
        ];
        for (knots, middle) in [
            (&points[2..], 0.9009094_f32),
            (&points[..], 0.8100891_f32),
            (&points[..4], 0.72042084_f32),
        ] {
            let curve = Curve {
                points: knots.to_vec(),
                knots: vec![],
                mode: "spline".into(),
                upper: 2.,
            };
            let mut out = [0.; 7];
            PreparedCurve::new(&curve, TICKS, 1.)
                .unwrap()
                .fill(4095 * TICKS, 4096 * TICKS, &mut out)
                .unwrap();
            assert_eq!([out[0], out[3], out[6]], [0.5, middle, 1.125]);
        }
    }
    #[test]
    fn holds_exact_sample_change_and_rejects_bad_knots() {
        let mut c = linear();
        c.mode = "step".into();
        let mut out = [0.; 5];
        PreparedCurve::new(&c, 1, 1.)
            .unwrap()
            .fill(0, 4, &mut out)
            .unwrap();
        assert_eq!(out, [0., 0., 0., 0., 1.]);
        c.knots = vec![0., 0.];
        assert!(PreparedCurve::new(&c, 1, 1.).is_err());
        c.knots = vec![0., 1.5];
        c.mode = "spline".into();
        PreparedCurve::new(&c, 8, 1.)
            .unwrap()
            .fill(0, 12, &mut out)
            .unwrap();
        assert_eq!(out, [0., 0.25, 0.5, 0.75, 1.]);
    }
}
