/*
 * Copyright (C) 2017-2019 Robin Gareus <robin@gareus.org>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */
// SPDX-License-Identifier: GPL-2.0-or-later
// Modified 2026-12-17 for DAW Lab. Direct Rust port of gain_to_position,
// position_to_gain and interpolate_gain from Ardour 9.8, libs/pbd/pbd/control_math.h
// (22ed8656c2533e325322ff11831448e5123e0d4b). Added a bounded dB UI and tests.
// The copyright and license above apply to the original source. See docs/port.md.

//! Fader taper and automation from Ardour, plus an adapter for the project range.
//! Compute positions on the control thread, outside the audio callback.

use std::f64::consts::LN_2;

const TINY_NUMBER: f64 = 0.0000001;

/// Raw Ardour taper. A linear gain of 0 is silence, 1 is unity and 2 is full throw.
/// Use zero, or a gain above 2^-32 up to 2 on the monotonic part of the curve.
pub fn gain_to_position(g: f64) -> f64 {
    if g == 0.0 {
        return 0.0;
    }
    ((6.0 * g.ln() / LN_2 + 192.0) / 198.0).powf(8.0)
}

/// Inverse taper. Input is a normalized fader position from 0 to 1.
pub fn position_to_gain(pos: f64) -> f64 {
    if pos == 0.0 {
        return 0.0;
    }
    (((pos.powf(1.0 / 8.0) * 198.0) - 192.0) / 6.0 * LN_2).exp()
}

/// Interpolate linear gain values in fader space. Inputs are in 0..=upper,
/// with a positive maximum (normally 2.0) and a fraction in 0..=1.
/// Ardour adds 1e-7 to both endpoints, even at silence. Handle mute separately.
pub fn interpolate_gain(from: f64, to: f64, fraction: f64, upper: f64) -> f64 {
    let from = from + TINY_NUMBER;
    let to = to + TINY_NUMBER;
    if (to - from).abs() < TINY_NUMBER {
        return to;
    }
    let g0 = gain_to_position(from * 2.0 / upper);
    let g1 = gain_to_position(to * 2.0 / upper);
    let diff = g1 - g0;
    position_to_gain(g0 + fraction * diff) * upper / 2.0
}

// DAW Lab's output control stores integer dB, with no sentinel for silence.
// These are the raw control_math.h positions for -48 dB and +6 dB.
const MIN_POS: f64 = 0.078_983_930_593_296_9;
const MAX_POS: f64 = 0.999_170_829_060_938_5;

/// Normalize the part of the original taper covered by the project (-48 to +6 dB).
pub fn db_to_slider(db: f32) -> f32 {
    if db.is_nan() || db <= -48.0 {
        return 0.0;
    }
    if db >= 6.0 {
        return 1.0;
    }
    let pos = gain_to_position(10.0_f64.powf(f64::from(db) / 20.0));
    ((pos - MIN_POS) / (MAX_POS - MIN_POS)).clamp(0.0, 1.0) as f32
}

/// Project dB for a normalized GUI position. Zero travel is -48 dB, not mute.
/// Round only when committing to the integer model.
pub fn slider_to_db(position: f32) -> f32 {
    if position.is_nan() || position <= 0.0 {
        return -48.0;
    }
    if position >= 1.0 {
        return 6.0;
    }
    let pos = MIN_POS + f64::from(position) * (MAX_POS - MIN_POS);
    (20.0 * position_to_gain(pos).log10()).clamp(-48.0, 6.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, reference: f64) {
        assert!(
            (actual - reference).abs() < 2e-13,
            "{actual} != {reference}"
        );
    }

    #[test]
    fn taper_matches_cpp_samples() {
        // Computed with the unmodified C++ header shipped alongside the port.
        for (x, p, g) in [
            (0., 0., 0.),
            (0.125, 0.4665073802097333, 0.010646172215477546),
            (0.25, 0.6064318906888626, 0.05254079000878272),
            (0.5, 0.7817867535191608, 0.29960496262467706),
            (0.75, 0.9037041679632021, 0.8915544334187354),
            (1., 1., 2.),
        ] {
            close(gain_to_position(2.0 * x), p);
            close(position_to_gain(x), g);
        }
    }

    #[test]
    fn automation_matches_cpp_including_offset() {
        close(interpolate_gain(0.1, 1.9, 0.5, 2.), 0.6123895400577583);
        close(interpolate_gain(0., 1., 0.5, 2.), 0.1586856721006003);
        close(interpolate_gain(2., 0.2, 0.75, 3.), 0.42708930347355184);
        close(interpolate_gain(0.5, 0.5, 0.3, 2.), 0.5000001);
        close(interpolate_gain(0., 5e-8, 0.5, 2.), 1.5e-7);
        close(interpolate_gain(0., 0., 0., 2.), 1e-7);
    }

    #[test]
    fn round_trip_full_throw() {
        let mut last = 0.;
        for i in 1..=8192 {
            let x = f64::from(i) / 8192.;
            let gain = position_to_gain(x);
            assert!(gain > last);
            close(gain_to_position(gain), x);
            last = gain;
        }
    }

    #[test]
    fn gui_matches_project_range_and_preserves_every_db_step() {
        close(gain_to_position(10.0_f64.powf(-48. / 20.)), MIN_POS);
        close(gain_to_position(10.0_f64.powf(6. / 20.)), MAX_POS);
        let mut last = -1.;
        for db in -48_i16..=6 {
            let pos = db_to_slider(f32::from(db));
            assert!(pos > last && pos <= 1.);
            assert_eq!(slider_to_db(pos).round() as i16, db);
            last = pos;
        }
        assert!((db_to_slider(0.) - 0.763_760_9).abs() < 1e-7);
    }

    #[test]
    fn gui_saturates_outside_the_track() {
        for x in [-1., f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(slider_to_db(x), -48.);
        }
        assert_eq!(slider_to_db(f32::INFINITY), 6.);
        assert_eq!(db_to_slider(-100.), 0.);
        assert_eq!(db_to_slider(f32::NAN), 0.);
        assert_eq!(db_to_slider(100.), 1.);
    }
}
