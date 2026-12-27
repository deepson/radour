// SPDX-License-Identifier: GPL-3.0-or-later
//! Independent sample positions use the same local coefficients as the
//! waveform worker. Only construct this after checking the knot order.
use super::{Curve, Span};

pub(crate) struct SampleClock {
    before: f32,
    // Ceil the transition to the first affected integer sample. The curve
    // itself still uses the fractional knot and its original neighbours.
    runs: Vec<(i64, Span)>,
}
impl SampleClock {
    pub fn new(curve: &Curve) -> Self {
        Self {
            before: curve.points.first().map_or(1., |p| p.1 as f32),
            runs: (0..curve.points.len())
                .map(|i| (curve.x(i).ceil() as i64, curve.span(i + 1)))
                .collect(),
        }
    }

    pub fn fill(&self, start: i64, out: &mut [f32]) {
        let mut next = self.runs.partition_point(|(at, _)| *at <= start);
        for (i, dst) in out.iter_mut().enumerate() {
            let at = start + i as i64;
            while next < self.runs.len() && self.runs[next].0 <= at {
                next += 1
            }
            *dst = if next == 0 {
                self.before
            } else {
                self.runs[next - 1].1.at(at) as f32
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_clock_matches_the_display_at_large_positions_and_fractional_knots() {
        for mode in ["step", "linear", "gain", "log", "spline"] {
            for origin in [0_i64, 51_840_000_000] {
                let x = origin as f64;
                let curve = Curve {
                    points: vec![
                        (origin + 1, 0.2),
                        (origin + 1, 0.9),
                        (origin + 2, 1.3),
                        (origin + 4, 0.28),
                        (origin + 7, 0.55),
                    ],
                    knots: vec![x + 0.625, x + 1.25, x + 1.75, x + 4., x + 7.125],
                    upper: 2.,
                    mode: mode.into(),
                };
                let expected: [f32; 12] =
                    std::array::from_fn(|i| curve.at(origin + i as i64) as f32);
                let clock = SampleClock::new(&curve);
                for split in 0..=expected.len() {
                    let mut out = [f32::NAN; 12];
                    clock.fill(origin, &mut out[..split]);
                    clock.fill(origin + split as i64, &mut out[split..]);
                    assert_eq!(
                        out.map(f32::to_bits),
                        expected.map(f32::to_bits),
                        "{mode} @{origin}+{split}"
                    );
                }
            }
        }
    }
}
