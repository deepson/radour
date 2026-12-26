// SPDX-License-Identifier: GPL-3.0-or-later
//! Interactive preview port of AudioRegion::set_fade_in/out and curve helpers.
//! Source: libs/ardour/audioregion.cc, Ardour 22ed8656c2533e325322ff11831448e5123e0d4b
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/audioregion.cc#L1392-L1534>
//! (GPL-2.0-or-later). Native AudioRegion remains authoritative on release.
//! REG-03, REG-04. Compare both sets of knots in test_live_ui.py --edits.
//! Copyright (C) 2006-2014 David Robillard <d@drobilla.net>
//! Copyright (C) 2006-2017 Paul Davis <paul@linuxaudiosystems.com>
//! Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
//! Copyright (C) 2012-2019 Robin Gareus <robin@gareus.org>
//! Copyright (C) 2015-2018 Ben Loftis <ben@harrisonconsoles.com>
//! Copyright (C) 2016-2017 Nick Mainsbridge <mainsbridge@gmail.com>
//! Copyright (C) 2016 Tim Mayberry <mojofunk@gmail.com>
use super::clips;
use std::sync::Arc;

const FLOOR: f64 = 1e-7_f32 as f64;
type Points = Vec<(i64, f64)>;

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
fn preset(len: i64, kind: &str, input: bool) -> (Points, Points) {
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
        _ => vec![(0, 1.), (len, FLOOR)],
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
    (points, inverse)
}

pub(super) fn project(shape: &mut clips::Shape, input: bool, len: i64, kind: &str) {
    if input {
        shape.in_on = len > 0;
    } else {
        shape.out_on = len > 0;
    }
    if len == 0 {
        return;
    }
    let edge = usize::from(!input);
    let curve = Arc::make_mut(if input {
        &mut shape.fade_in
    } else {
        &mut shape.fade_out
    });
    if kind == "keep" {
        let scale = |c: &mut clips::Curve| {
            let ratio = len as f64 / c.len().max(1) as f64;
            for t in &mut c.knots {
                *t *= ratio;
            }
            for (i, (t, _)) in c.points.iter_mut().enumerate() {
                *t = c.knots.get(i).copied().unwrap_or(*t as f64 * ratio).round() as i64;
            }
        };
        scale(curve);
        if let Some(inv) = &mut shape.inverse[edge] {
            scale(Arc::make_mut(inv));
        }
        return;
    }
    let (main, inverse) = preset(len, kind, input);
    let make = |points: Points| clips::Curve {
        knots: vec![],
        points,
        mode: "spline".into(),
        upper: curve.upper,
    };
    let other = make(inverse);
    *curve = make(main);
    shape.inverse[edge] = Some(Arc::new(other));
}

#[cfg(test)]
mod tests {
    use super::{preset, reverse};
    #[test]
    fn native_fade_positions_and_paired_power() {
        for n in [64, 2159, 12000, 136681] {
            for kind in ["fast", "slow", "linear", "power", "symmetric"] {
                for input in [true, false] {
                    let (p, q) = preset(n, kind, input);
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
