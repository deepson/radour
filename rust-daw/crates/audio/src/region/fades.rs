// SPDX-License-Identifier: GPL-3.0-or-later
//! Port of AudioRegion::set_fade_in/out and curve helpers.
//! Source: libs/ardour/audioregion.cc, Ardour 22ed8656c2533e325322ff11831448e5123e0d4b
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/audioregion.cc#L1392-L1534>
//! (GPL-2.0-or-later). See also ControlList::extend_to and timepos_t::scale.
//! REG-03, REG-04. Compare both sets of knots in tools/lab/perf/region_audio.py.
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/evoral/ControlList.cc#L292-L306>
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/temporal/timeline.cc#L593-L600>
//! Copyright (C) 2006-2014 David Robillard <d@drobilla.net>
//! Copyright (C) 2006-2017 Paul Davis <paul@linuxaudiosystems.com>
//! Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
//! Copyright (C) 2012-2019 Robin Gareus <robin@gareus.org>
//! Copyright (C) 2015-2018 Ben Loftis <ben@harrisonconsoles.com>
//! Copyright (C) 2016-2017 Nick Mainsbridge <mainsbridge@gmail.com>
//! Copyright (C) 2016 Tim Mayberry <mojofunk@gmail.com>
use crate::automation::Curve;

const MIN_LENGTH: i64 = 64;
const FLOOR: f64 = 1e-7_f32 as f64;
pub type Points = Vec<(i64, f64)>;

fn reverse(points: &Points, len: i64) -> Points {
    points.iter().rev().map(|(t, v)| (len - *t, *v)).collect()
}
fn decay(len: i64, drop: f32) -> Points {
    let step = 10_f32.powf(drop / 32. * 0.05);
    let mut gain = 1_f32;
    let mut points = vec![(0, 1.)];
    for i in 1..31 {
        gain *= step;
        points.push((len * i / 32, f64::from(gain)));
    }
    points.push((len, FLOOR));
    points
}
/// Generate the paired forward and inverse controls for an audio region.
/// Lengths start at 64 frames, as in AudioRegion::set_fade_in_length.
/// No processing, window or active engine is needed.
pub fn preset(len: i64, kind: &str, input: bool) -> Result<(Points, Points), &'static str> {
    if !(MIN_LENGTH..=i64::MAX / 32).contains(&len) {
        return Err("fade length");
    }
    let mut points = match kind {
        "power" => {
            let mut p = vec![(0, if input { FLOOR } else { 1. })];
            for i in 1..32 {
                // Preserve the single-precision position and truncation in Ardour.
                let dist = i as f32 / 33.;
                let angle = f64::from(dist) * std::f64::consts::FRAC_PI_2;
                p.push((
                    (len as f32 * dist) as i64,
                    if input { angle.sin() } else { angle.cos() },
                ));
            }
            p.push((len, if input { 1. } else { FLOOR }));
            p
        }
        "fast" => decay(len, -60.),
        "slow" => {
            let db = |v: f64| f64::from(20. * (v as f32).log10());
            decay(len, -1.)
                .into_iter()
                .zip(decay(len, -80.))
                .enumerate()
                .map(|(i, ((at, a), (_, b)))| {
                    let ratio = i as f64 / 32.;
                    let gain = db(a) * (1. - ratio) + db(b) * ratio;
                    (at, f64::from(10_f32.powf(gain as f32 * 0.05)))
                })
                .collect()
        }
        "symmetric" => {
            let mut p = vec![(0, 1.), (len / 2, 0.6)];
            let split = 0.7;
            for i in 2..9 {
                let time = len as f64 * (split + (1. - split) * f64::from(i) / 9.);
                let gain = ((1. - split) * 0.5_f64.powi(i)) as f32;
                p.push((time as i64, f64::from(gain)));
            }
            p.push((len, FLOOR));
            p
        }
        "linear" => vec![(0, 1.), (len, FLOOR)],
        _ => return Err("unknown fade shape"),
    };
    if input && kind != "power" {
        points = reverse(&points, len);
    }
    let inverse = if matches!(kind, "fast" | "slow") {
        points
            .iter()
            .map(|&(at, v)| {
                let g = v as f32;
                (at, f64::from((1. - g * g).max(0.).sqrt()))
            })
            .collect()
    } else {
        reverse(&points, len)
    };
    Ok((points, inverse))
}

/// Reproduce timepos_t::scale: both the source and destination ends are
/// integer superclock positions. The scaled control point is rounded to a
/// tick, then floored to a sample. Preserve fractional knots for the spline.
/// As in AudioRegion::set_fade_in_length/set_fade_out_length, a positive
/// request shorter than 64 samples (anchored trim) still spans 64 samples.
/// No partial updates if an imported curve or its timebase is invalid.
pub fn resize(curve: &mut Curve, length: i64, clock: u64, rate: u32) -> Result<(), &'static str> {
    if length <= 0
        || rate == 0
        || clock < u64::from(rate)
        || clock > u64::from(u32::MAX)
        || curve.points.len() < 2
        || !curve.knots.is_empty() && curve.knots.len() != curve.points.len()
    {
        return Err("fade dimensions");
    }
    let clock = i128::from(clock);
    let rate = i128::from(rate);
    let to_ticks = |frames: i64| (i128::from(frames) * clock + rate / 2) / rate;
    let unit = to_ticks(1) as f64;
    let tick = |index: usize| {
        if curve.knots.is_empty() {
            to_ticks(curve.points[index].0)
        } else {
            (curve.knots[index] * unit).round() as i128
        }
    };
    let end = tick(curve.points.len() - 1);
    let target = to_ticks(length.max(MIN_LENGTH));
    if end <= 0
        || target <= 0
        || end > i128::from(i64::MAX)
        || target > i128::from(i64::MAX)
        || curve.knots.iter().any(|t| !t.is_finite() || *t < 0.)
        || curve.points.iter().any(|(t, _)| *t < 0)
    {
        return Err("fade end");
    }
    let mut previous = -1;
    let mut knots = Vec::with_capacity(curve.points.len());
    for i in 0..curve.points.len() {
        let t = tick(i);
        if t < previous || t > end {
            return Err("fade order");
        }
        previous = t;
        // Two positive i64 operands and half the divisor always fit i128.
        let scaled = (t * target + end / 2) / end;
        knots.push(scaled as i64);
    }
    for ((sample, _), &at) in curve.points.iter_mut().zip(&knots) {
        *sample = (i128::from(at) * rate / clock) as i64;
    }
    curve.knots = knots.into_iter().map(|t| t as f64 / unit).collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Curve, preset, resize, reverse};

    fn test_curve() -> Curve {
        Curve {
            points: vec![(0, 0.), (1, 0.25), (64, 1.)],
            knots: Vec::new(),
            mode: "spline".into(),
            upper: 1.,
        }
    }

    #[test]
    fn drag_rounds_ticks_then_floors_samples() {
        let clock = 282_240_000;
        for rate in [44_100, 48_000, 88_200, 96_000, 192_000] {
            let mut curve = test_curve();
            resize(&mut curve, 127, clock, rate).unwrap();
            let unit = clock / rate as u64;
            let tick = (unit * 127 + 32) / 64;
            assert_eq!(curve.points, [(0, 0.), (1, 0.25), (127, 1.)]);
            assert_eq!(curve.knots, [0., tick as f64 / unit as f64, 127.]);
            resize(&mut curve, 320, clock, rate).unwrap();
            let tick = (tick * 320 + 63) / 127;
            assert_eq!(curve.points[1].0, (tick / unit) as i64);
            assert_eq!(curve.knots[1], tick as f64 / unit as f64);
        }
    }

    #[test]
    fn anchored_trim_uses_native_minimum_for_both_fade_curves() {
        let clock = 282_240_000;
        for rate in [44_100, 48_000, 192_000] {
            let ticks = (clock / u64::from(rate)) as i64;
            for input in [true, false] {
                let (main, inverse) = preset(319, "power", input).unwrap();
                for points in [main, inverse] {
                    let source = Curve {
                        points,
                        ..test_curve()
                    };
                    for (requested, expected) in [(1, 64), (63, 64), (64, 64), (65, 65)] {
                        let mut curve = source.clone();
                        resize(&mut curve, requested, clock, rate).unwrap();
                        assert_eq!(curve.len(), expected, "requested {requested}");
                        for (i, &(time, gain)) in source.points.iter().enumerate() {
                            let tick = (time * expected * ticks + 159) / 319;
                            assert_eq!(curve.points[i], (tick / ticks, gain));
                            assert_eq!(curve.knots[i], tick as f64 / ticks as f64);
                        }
                        crate::automation::PreparedCurve::new(&curve, ticks, 1.).unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn malformed_import_cannot_leave_half_a_curve() {
        let mut curve = test_curve();
        curve.knots = vec![0., 64.1, 64.];
        let saved = curve.clone();
        assert!(resize(&mut curve, 127, 282_240_000, 48_000).is_err());
        assert_eq!(curve, saved);
        for (len, clock, rate) in [
            (0, 48_000, 48_000),
            (127, 0, 48_000),
            (127, 1, 0),
            (i64::MAX, 282_240_000, 48_000),
        ] {
            let mut curve = test_curve();
            assert!(resize(&mut curve, len, clock, rate).is_err());
            assert_eq!(curve, test_curve());
        }
        assert!(preset(63, "power", false).is_err());
        assert!(preset(100, "unsupported", true).is_err());
    }

    #[test]
    fn native_fade_positions_and_paired_power() {
        for n in [64, 2159, 12000, 136681] {
            for kind in ["fast", "slow", "linear", "power", "symmetric"] {
                for input in [true, false] {
                    let (p, q) = preset(n, kind, input).unwrap();
                    for data in [&p, &q] {
                        assert_eq!(data.first().unwrap().0, 0);
                        assert_eq!(data.last().unwrap().0, n);
                        assert!(data.windows(2).all(|a| a[0].0 < a[1].0));
                        assert!(data.iter().all(|(_, v)| (0.0..=1.0).contains(v)));
                    }
                    if matches!(kind, "fast" | "slow") {
                        for ((t, a), (u, b)) in p.iter().zip(q) {
                            assert_eq!(*t, u);
                            assert!((a * a + b * b - 1.).abs() < 2e-6);
                        }
                    } else {
                        assert_eq!(q, reverse(&p, n));
                    }
                }
            }
        }
    }
}
