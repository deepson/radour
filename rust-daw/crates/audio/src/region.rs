// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio-domain, single-channel region reads without region FX. Derived from
//! Ardour's AudioRegion::read_at (libs/ardour/audioregion.cc, 22ed8656).
//! Copyright (C) 2006-2014 David Robillard, 2006-2017 Paul Davis,
//! 2007-2012 Carl Hetherington, 2012-2019 Robin Gareus, 2015-2018 Ben Loftis,
//! 2016-2017 Nick Mainsbridge, 2016 Tim Mayberry.
//!
//! The caller resolves playlist order and intersects each read with the
//! active region. Input is a decoded channel starting at the source offset
//! plus the region-local position. The destination contains lower layers.
//! No filesystem, allocation, locks or reference counting in the read path.

use crate::automation::{Curve, PreparedCurve, SampleClock};

pub mod disk;
pub mod fades;
pub mod layers;
pub mod playlist;

/// Active fade and optional second curve applied to lower opaque layers.
/// Both curves have the same origin. A missing inverse means 1 - forward.
#[derive(Clone, Copy)]
pub struct Fade<'a> {
    pub forward: &'a Curve,
    pub inverse: Option<&'a Curve>,
}

/// Snapshot of the effective controls. Omit a disabled envelope or fade.
/// A muted region must be skipped by the playlist, unlike zero region gain,
/// which can still hide a lower layer.
#[derive(Clone, Copy)]
pub struct RegionControls<'a> {
    pub length: i64,
    pub ticks_per_sample: i64,
    pub scale: f32,
    pub opaque: bool,
    pub envelope: Option<&'a Curve>,
    pub fade_in: Option<Fade<'a>>,
    pub fade_out: Option<Fade<'a>>,
}

/// Timing is explicit. Never reinterpret an existing Ardour playlist
/// merely because a different buffer size is requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    /// Match the native vector, including the right endpoint.
    Ardour,
    /// Sample at integer positions with the waveform worker's local curves.
    SampleClock,
}
enum Projected {
    Ardour(PreparedCurve),
    SampleClock(SampleClock),
}
impl Projected {
    fn fill(&self, start: i64, ticks: i64, output: &mut [f32]) -> Result<(), &'static str> {
        match self {
            Self::Ardour(curve) => {
                curve.fill(start * ticks, (start + output.len() as i64) * ticks, output)
            }
            Self::SampleClock(curve) => {
                curve.fill(start, output);
                Ok(())
            }
        }
    }
}
struct Edge {
    start: i64,
    end: i64,
    forward: Projected,
    inverse: Option<Projected>,
}

pub struct PreparedRegion {
    length: i64,
    ticks: i64,
    scale: f32,
    opaque: bool,
    envelope: Option<Projected>,
    edges: [Option<Edge>; 2],
}

impl PreparedRegion {
    /// Build and validate an immutable snapshot on the control thread.
    pub fn new(c: RegionControls<'_>) -> Result<Self, &'static str> {
        Self::with_timing(c, Timing::Ardour)
    }

    /// The sample-clock option is intended for new autonomous Rust plans.
    /// Both modes validate the exact same superclock coordinates.
    pub fn with_timing(c: RegionControls<'_>, timing: Timing) -> Result<Self, &'static str> {
        if c.length <= 0
            || c.ticks_per_sample <= 0
            || !c.scale.is_finite()
            || c.length
                .checked_mul(c.ticks_per_sample)
                .is_none_or(|t| t > crate::automation::MAX_TICK)
        {
            return Err("invalid region descriptor");
        }
        let prepare = |curve: &Curve| -> Result<Projected, &'static str> {
            let native = PreparedCurve::new(curve, c.ticks_per_sample, 1.)?;
            Ok(match timing {
                Timing::Ardour => Projected::Ardour(native),
                Timing::SampleClock => Projected::SampleClock(SampleClock::new(curve)),
            })
        };
        let edge = |fade: Fade<'_>, outgoing: bool| -> Result<Edge, &'static str> {
            let len = fade.forward.len();
            if len <= 0 || len > c.length {
                return Err("invalid fade length");
            }
            let start = if outgoing { c.length - len } else { 0 };
            Ok(Edge {
                start,
                end: start + len,
                forward: prepare(fade.forward)?,
                inverse: fade.inverse.map(prepare).transpose()?,
            })
        };
        Ok(Self {
            length: c.length,
            ticks: c.ticks_per_sample,
            scale: c.scale,
            opaque: c.opaque,
            envelope: c.envelope.map(prepare).transpose()?,
            edges: [
                c.fade_in.map(|f| edge(f, false)).transpose()?,
                c.fade_out.map(|f| edge(f, true)).transpose()?,
            ],
        })
    }

    /// Mix exactly one region intersection. Positions are in samples.
    /// The caller lends a mutable block of source samples and a gain buffer
    /// at least as large. On invalid bounds all buffers remain untouched.
    /// In Ardour timing the exact block size affects interpolation.
    pub fn mix(
        &self,
        offset: i64,
        source: &mut [f32],
        below: &mut [f32],
        scratch: &mut [f32],
    ) -> Result<(), &'static str> {
        let n = source.len();
        if offset < 0
            || offset > self.length
            || n > i32::MAX as usize
            || n as i64 > self.length - offset
            || below.len() != n
            || scratch.len() < n
        {
            return Err("invalid region read");
        }
        let end = offset + n as i64;
        let gain = &mut scratch[..n];
        if let Some(curve) = &self.envelope {
            curve.fill(offset, self.ticks, gain)?;
            // Match the optimized Waf reference. Applying the two gains
            // as a single precomputed factor changes the final f32 bit.
            for (s, g) in source.iter_mut().zip(gain.iter()) {
                *s = (*s * *g) * self.scale;
            }
        } else if self.scale != 1. {
            for s in source.iter_mut() {
                *s *= self.scale;
            }
        }

        // Ardour applies the left and right overlaps in order, even when
        // their ranges intersect. Only the uncovered body is copied.
        let (mut body_start, mut body_end) = (0, n);
        for (index, edge) in self.edges.iter().enumerate() {
            let Some(edge) = edge else { continue };
            let lo = offset.max(edge.start);
            let hi = end.min(edge.end);
            if lo >= hi {
                continue;
            }
            let a = (lo - offset) as usize;
            let b = (hi - offset) as usize;
            if index == 0 {
                body_start = b;
            } else {
                body_end = a;
            }
            let out = &mut below[a..b];
            let g = &mut gain[..b - a];
            let start = lo - edge.start;
            if let Some(inverse) = edge.inverse.as_ref().filter(|_| self.opaque) {
                inverse.fill(start, self.ticks, g)?;
                for (d, &v) in out.iter_mut().zip(g.iter()) {
                    *d *= v;
                }
            }
            edge.forward.fill(start, self.ticks, g)?;
            if self.opaque && edge.inverse.is_none() {
                for (d, &v) in out.iter_mut().zip(g.iter()) {
                    *d *= 1. - v;
                }
            }
            for ((d, &s), &v) in out.iter_mut().zip(&source[a..b]).zip(g.iter()) {
                *d += s * v;
            }
        }
        if body_start < body_end {
            let input = &source[body_start..body_end];
            let out = &mut below[body_start..body_end];
            if self.opaque {
                out.copy_from_slice(input);
            } else {
                for (d, &s) in out.iter_mut().zip(input) {
                    *d += s;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(a: f64, b: f64) -> Curve {
        Curve {
            points: vec![(0, a), (3, b)],
            knots: vec![],
            mode: "linear".into(),
            upper: 2.,
        }
    }

    fn plain() -> RegionControls<'static> {
        RegionControls {
            length: 8,
            ticks_per_sample: 10_584,
            scale: 1.,
            opaque: true,
            envelope: None,
            fade_in: None,
            fade_out: None,
        }
    }

    #[test]
    fn lower_layer_has_its_own_curve_and_transparent_keeps_it_at_unity() {
        let (up, down, inv) = (ramp(0., 1.), ramp(1., 0.), ramp(1., 0.5));
        let controls = RegionControls {
            fade_in: Some(Fade {
                forward: &up,
                inverse: Some(&inv),
            }),
            fade_out: Some(Fade {
                forward: &down,
                inverse: None,
            }),
            ..plain()
        };
        let mut out = [2.; 8];
        let mut scratch = [-9.; 10];
        PreparedRegion::new(controls)
            .unwrap()
            .mix(0, &mut [1.; 8], &mut out, &mut scratch)
            .unwrap();
        assert_eq!(out, [2., 2., 2., 1., 1., 1., 1.5, 2.]);
        assert_eq!(scratch[8..], [-9., -9.]);
        out.fill(2.);
        PreparedRegion::new(RegionControls {
            opaque: false,
            ..controls
        })
        .unwrap()
        .mix(0, &mut [1.; 8], &mut out, &mut scratch)
        .unwrap();
        assert_eq!(out, [2., 2.5, 3., 3., 3., 3., 2.5, 2.]);
    }

    #[test]
    fn seek_across_body_and_exit_attenuates_after_gain_and_envelope() {
        let (down, env) = (ramp(1., 0.), ramp(0., 0.5));
        let r = PreparedRegion::new(RegionControls {
            envelope: Some(&env),
            scale: -2.,
            fade_out: Some(Fade {
                forward: &down,
                inverse: None,
            }),
            ..plain()
        })
        .unwrap();
        let mut out = [1.; 4];
        r.mix(4, &mut [1.; 4], &mut out, &mut [0.; 4]).unwrap();
        assert_eq!(out, [-1., -1., 0., 1.]);
        r.mix(7, &mut [1.], &mut out[..1], &mut [0.]).unwrap();
        assert!((out[0] + 1.).abs() < 1e-6);
    }

    #[test]
    fn overlapping_fades_apply_in_playlist_order_without_negative_body() {
        let (up, down) = (ramp(0., 1.), ramp(1., 0.));
        let r = PreparedRegion::new(RegionControls {
            length: 4,
            fade_in: Some(Fade {
                forward: &up,
                inverse: None,
            }),
            fade_out: Some(Fade {
                forward: &down,
                inverse: None,
            }),
            ..plain()
        })
        .unwrap();
        let mut out = [0.; 4];
        r.mix(0, &mut [1.; 4], &mut out, &mut [0.; 4]).unwrap();
        assert_eq!(out, [0., 1., 1., 0.]);
    }

    #[test]
    fn envelope_rounds_before_region_scale_as_in_the_release_build() {
        let env = ramp(0.713, 0.713);
        let r = PreparedRegion::new(RegionControls {
            scale: 0.831,
            envelope: Some(&env),
            ..plain()
        })
        .unwrap();
        let mut out = [0.];
        r.mix(0, &mut [0.3], &mut out, &mut [0.]).unwrap();
        assert_eq!(out[0].to_bits(), 0x3e36_0455);
    }

    #[test]
    fn invalid_reads_are_atomic_and_zero_gain_still_replaces_lower_audio() {
        let r = PreparedRegion::new(RegionControls {
            scale: 0.,
            ..plain()
        })
        .unwrap();
        let (mut src, mut out, mut g) = ([1.; 4], [2.; 4], [3.; 4]);
        for offset in [-1, 5, i64::MAX] {
            assert!(r.mix(offset, &mut src, &mut out, &mut g).is_err());
        }
        assert!(r.mix(0, &mut src, &mut out, &mut g[..3]).is_err());
        assert!(r.mix(0, &mut src, &mut out[..3], &mut g).is_err());
        assert_eq!((src, out, g), ([1.; 4], [2.; 4], [3.; 4]));
        r.mix(4, &mut src, &mut out, &mut g).unwrap();
        assert_eq!(out, [0.; 4]);
        r.mix(8, &mut [], &mut [], &mut []).unwrap();
    }
}
