// SPDX-License-Identifier: GPL-3.0-or-later
//! MIX-02. Opt-in constrained cubic for long timelines. Derivatives come
//! from the same neighbouring secants as the native Evoral spline.
//! All geometry here is relative to the current interval or read.
use super::{Curve, Knot, Mode, PreparedCurve};

impl PreparedCurve {
    /// Prepare a numerically stable cubic for an explicitly selected spline.
    /// This changes the native rounding and can change playback. Use
    /// [Self::new] when compatibility with Evoral takes priority.
    ///
    /// The endpoints, neighbour tangents, and vector padding follow the
    /// native law. With three or more knots each interior position is the
    /// floor of its exact tick offset from the start of the active span.
    /// No cubic uses powers of absolute session time. Other interpolation
    /// modes are rejected. No gain limits or clipping are applied.
    pub fn new_local_spline(
        curve: &Curve,
        ticks_per_sample: i64,
        default: f32,
    ) -> Result<Self, &'static str> {
        if curve.mode != "spline" {
            return Err("local cubic requires spline interpolation");
        }
        Self::prepare(curve, ticks_per_sample, default, Mode::LocalSpline)
    }
}

// Convert endpoint derivatives to Bézier controls on [0,1]. An interior
// tangent has the sign of this secant and magnitude at most twice its
// magnitude. At a reversal or plateau it is zero. Consequently these
// control ordinates stay between the two sample values.
pub(super) fn controls(a: f64, b: f64, width: f64, left: f64, right: f64) -> [f64; 4] {
    [a, a + left * width / 3., b - right * width / 3., b]
}

// Two points define a linear ramp at fractional ticks. Scale both distances
// by the number of steps before conversion to f64. The product needs at
// most 84 bits even for the longest supported vector.
pub(super) fn linear(a: &Knot, b: &Knot, lo: f64, hi: f64, out: &mut [f32]) {
    let steps = (out.len() - 1).max(1) as u128;
    let span = (b.x - a.x) as u128 * steps;
    let mut distance = (lo - a.x) as u128 * steps;
    let width = (hi - lo) as u128;
    for dst in out {
        let (near, far, offset) = if distance <= span / 2 {
            (a.y, b.y, distance)
        } else {
            (b.y, a.y, span - distance)
        };
        *dst = (near + (far - near) * (offset as f64 / span as f64)) as f32;
        distance += width;
    }
}

// Evaluate de Casteljau from the nearer endpoint. This avoids both loss
// of the distance from the right knot in 1-t and outward rounding when
// adding two nearly equal weighted levels near the f32 overflow boundary.
pub(super) fn value(poly: [f64; 4], left: f64, right: f64) -> f64 {
    let span = left + right;
    let ([a, b, c, d], t) = if left <= right {
        (poly, left / span)
    } else {
        let [a, b, c, d] = poly;
        ([d, c, b, a], right / span)
    };
    let mix = |l, r| l + (r - l) * t;
    let (ab, bc, cd) = (mix(a, b), mix(b, c), mix(c, d));
    mix(mix(ab, bc), mix(bc, cd))
}

// Equivalent to lo + floor(i * (hi-lo) / (n-1)). Keeping the remainder
// avoids both a wide product and a rounding drift on every sample. The
// caller has checked that the endpoints are exact ticks up to MAX_TICK.
pub(super) fn clock(lo: f64, hi: f64, n: usize) -> impl FnMut() -> f64 {
    let denominator = (n - 1).max(1) as u64;
    let width = (hi - lo) as u64;
    let (whole, part) = (width / denominator, width % denominator);
    let (mut offset, mut remainder) = (0_u64, 0_u64);
    move || {
        let x = lo + offset as f64;
        offset += whole;
        remainder += part;
        if remainder >= denominator {
            remainder -= denominator;
            offset += 1;
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_TICK;
    use super::*;

    fn curve(points: &[(i64, f64)]) -> Curve {
        Curve {
            points: points.to_vec(),
            knots: vec![],
            upper: 10.,
            mode: "spline".into(),
        }
    }

    #[test]
    fn short_ramp_limits_are_independent_of_absolute_timeline_position() {
        const TICKS: i64 = 5880;
        let mut reference = [0.; 4096];
        for start in [0, 960000, 172800000] {
            let at = start + 1278;
            let c = curve(&[
                (0, 0.25),
                (at - 2, 1.25),
                (at, 0.125),
                (at + 1, 1.625),
                (at + 21, 0.5),
                (at + 5000, 0.75),
            ]);
            let local = PreparedCurve::new_local_spline(&c, TICKS, 1.).unwrap();
            let mut out = [0.; 4096];
            local
                .fill(start * TICKS, (start + 4096) * TICKS, &mut out)
                .unwrap();
            // The critical one-sample span has zero tangents on both sides.
            let fraction = (1278 * TICKS / 4095) as f64 / TICKS as f64;
            let expected = 0.125 + 1.5 * fraction * fraction * (3. - 2. * fraction);
            assert_eq!(out[1278], expected as f32);
            assert!(out.iter().all(|v| (0.125..=1.625).contains(v)));
            if start == 0 {
                reference = out;
            } else {
                // Earlier points move the incoming tangent at at-2. The
                // two extrema and all subsequent knots move together.
                assert_eq!(&out[1278..], &reference[1278..]);
            }
        }
    }

    #[test]
    fn bounds_and_tangents_survive_plateaus_and_tightly_spaced_extrema() {
        for (min, max) in [(0., 2.), (0.1, 10.), (-1., 1.)] {
            let mid = (min + max) / 2.;
            let c = curve(&[
                (0, min),
                (17, mid),
                (12346, max),
                (12347, min),
                (13000, mid),
                (13576, mid),
                (15370, max),
                (16812, min),
            ]);
            let local = PreparedCurve::new_local_spline(&c, 1, 1.).unwrap();
            for w in c.points.windows(2) {
                let [(start, a), (end, b)] = [w[0], w[1]];
                let mut out = [0.; 257];
                local.fill(start, end, &mut out).unwrap();
                assert_eq!([out[0], out[256]], [a as f32, b as f32]);
                assert!(
                    out.iter()
                        .all(|v| (a.min(b) as f32..=a.max(b) as f32).contains(v))
                );
                assert!(
                    out.windows(2)
                        .all(|p| if a < b { p[0] <= p[1] } else { p[0] >= p[1] })
                );
            }
            for w in local.knots.windows(3) {
                let before = 3. * (w[1].y - w[1].poly[2]) / (w[1].x - w[0].x);
                let after = 3. * (w[2].poly[1] - w[1].y) / (w[2].x - w[1].x);
                assert!((before - after).abs() < 1e-14);
            }
        }
    }

    #[test]
    fn exact_clock_reaches_every_requested_knot_near_the_tick_limit() {
        for width in [1, 7, 5880, 10000503, MAX_TICK] {
            let lo = MAX_TICK - width;
            for n in [1_usize, 2, 7, 128, 4096] {
                let mut next = clock(lo as f64, MAX_TICK as f64, n);
                for i in 0..n {
                    let offset = i as u128 * width as u128 / (n - 1).max(1) as u128;
                    assert_eq!(next() as i64, lo + offset as i64);
                }
            }
        }
    }

    #[test]
    fn tiny_remaining_distance_keeps_its_weight_at_large_scales() {
        let span = 6_000_000_000_000_000;
        let high = f64::from(f32::MAX);
        let mut c = curve(&[(0, high), (span, 0.)]);
        let read = |curve: &Curve| {
            let prep = PreparedCurve::new_local_spline(curve, 1, 1.).unwrap();
            let mut out = [0.; 2];
            prep.fill(span - 1, span, &mut out).unwrap();
            assert_eq!(out[1], 0.);
            out[0]
        };
        let u = 1. / span as f64;
        assert_eq!(read(&c), (high * u) as f32);
        c.points.push((span + 1, 0.));
        assert_eq!(read(&c), (high * u * u * (1.5 - 0.5 * u)) as f32);
    }

    #[test]
    fn finite_nearly_equal_knots_stay_finite_at_the_f32_rounding_boundary() {
        // The last two distinct f64 values below the f32 overflow midpoint
        // round to the same finite level. A weighted sum at 1/10 can
        // round upwards and overflow during the final f32 conversion.
        let a = (2_f64.powi(128) - 2_f64.powi(103)).next_down();
        let b = a.next_down();
        for sign in [-1., 1.] {
            for n in [2, 3] {
                let c = curve(&[(0, sign * a), (10, sign * b), (20, sign * a)][..n]);
                let local = PreparedCurve::new_local_spline(&c, 1, 1.).unwrap();
                let mut out = [0.; 11];
                local.fill(0, 10, &mut out).unwrap();
                assert_eq!(out, [sign as f32 * f32::MAX; 11]);
            }
        }
    }

    #[test]
    fn local_interpolation_is_explicit_and_checks_its_descriptor() {
        let mut c = curve(&[]);
        c.mode = "linear".into();
        assert!(PreparedCurve::new_local_spline(&c, 1, 1.).is_err());
        c.mode = "spline".into();
        let mut out = [0.; 8];
        PreparedCurve::new_local_spline(&c, 1, 0.625)
            .unwrap()
            .fill(0, 7, &mut out)
            .unwrap();
        assert_eq!(out, [0.625; 8]);
        c.points.push((3, 1.25));
        PreparedCurve::new_local_spline(&c, 1, 1.)
            .unwrap()
            .fill(0, 7, &mut out)
            .unwrap();
        assert_eq!(out, [1.25; 8]);
        c.points.push((3, 0.));
        assert!(PreparedCurve::new_local_spline(&c, 1, 1.).is_err());
    }
}
