// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * Rust adaptation of Ardour 9.8 kmeterdsp.cc, vumeterdsp.cc, iec1ppmdsp.cc
 * and iec2ppmdsp.cc. Original code is GPL-2.0-or-later.
 * https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour
 * Copyright (C) 2008-2011, 2012 Fons Adriaensen <fons@linuxaudio.org>
 * Copyright (C) 2013-2019 Robin Gareus <robin@gareus.org>
 * Headers also copyright (C) 2013-2014 Paul Davis <paul@linuxaudiosystems.com>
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
//! Per-instance coefficients, inter-block group phase and bounded idle decay.
use super::MeterKind;

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Peak,
    K(f32),
    Vu(f32),
    Ppm {
        slow: f32,
        fast: f32,
        release: f32,
        gain: f32,
    },
}

impl Mode {
    pub fn new(kind: MeterKind, rate: u32) -> Self {
        use MeterKind::*;
        let fs = rate as f32;
        match kind {
            Peak | Peak0 => Self::Peak,
            Rms | K12 | K14 | K20 => Self::K(9.72 / fs),
            Vu => Self::Vu(11.1 / fs),
            Din | Nordic => Self::Ppm {
                slow: 450.0 / fs,
                fast: 1300.0 / fs,
                release: 1.0 - 5.4 / fs,
                gain: 0.5108,
            },
            Bbc | Ebu => Self::Ppm {
                slow: 200.0 / fs,
                fast: 860.0 / fs,
                release: 1.0 - 4.0 / fs,
                gain: 0.5141,
            },
        }
    }

    // One four-sample group of digital silence, without anti-denormal bias.
    fn silence(self) -> Matrix {
        match self {
            Self::K(w) | Self::Vu(w) => {
                let w = f64::from(w);
                let a = (1.0 - w).powi(4);
                let b = if matches!(self, Self::Vu(_)) {
                    (a - 1.0) * 0.5
                } else {
                    0.0
                };
                Matrix(a, b, 4.0 * w * a, 1.0 - 4.0 * w + 4.0 * w * b)
            }
            Self::Ppm { release, .. } => Matrix(f64::from(release), 0.0, 0.0, f64::from(release)),
            Self::Peak => Matrix(0.0, 0.0, 0.0, 0.0),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Detector {
    z1: f32,
    z2: f32,
    phase: u8,
    last: f32,
}

impl Detector {
    pub fn begin(&mut self, mode: Mode) {
        let (lo, hi) = match mode {
            Mode::K(_) => (0.0, 50.0),
            Mode::Vu(_) => (-20.0, 20.0),
            Mode::Ppm { .. } => (0.0, 20.0),
            Mode::Peak => return,
        };
        self.z1 = self.z1.clamp(lo, hi);
        self.z2 = self.z2.clamp(lo, hi);
    }

    // The K meter samples the second stage at block end. VU and PPM
    // retain maxima of four-sample groups. Partial groups cross callbacks.
    pub fn feed(&mut self, mode: Mode, magnitude: f32) -> f32 {
        // Keep f32 detector arithmetic finite even for pathological Float32
        // inputs. Raw sample peak and RMS are measured before this bound.
        let x = magnitude.min(1e18);
        let done = self.phase == 3;
        match mode {
            Mode::K(w) => {
                self.z1 += w * (x * x - self.z1);
                if done {
                    self.z2 += 4.0 * w * (self.z1 - self.z2);
                }
            }
            Mode::Vu(w) => {
                self.z1 += w * (x - self.z2 * 0.5 - self.z1);
                if done {
                    self.z2 += 4.0 * w * (self.z1 - self.z2);
                    self.last = (1.5 * 1.571) * self.z2.max(0.0);
                }
            }
            Mode::Ppm {
                slow,
                fast,
                release,
                gain,
            } => {
                if self.phase == 0 {
                    self.z1 *= release;
                    self.z2 *= release;
                }
                if x > self.z1 {
                    self.z1 += slow * (x - self.z1);
                }
                if x > self.z2 {
                    self.z2 += fast * (x - self.z2);
                }
                if done {
                    self.last = gain * (self.z1 + self.z2);
                }
            }
            Mode::Peak => return 0.0,
        }
        self.phase = (self.phase + 1) & 3;
        if done && !matches!(mode, Mode::K(_)) {
            self.last
        } else {
            0.0
        }
    }

    pub fn end(&mut self, mode: Mode, frames: usize, maximum: f32) -> f32 {
        // Preserve Ardour's denormal guards for ordinary callback sizes.
        // Never inject a bias partway through a group. Scale the guards
        // down on short fragments so repeated tiny calls stay below the
        // display floor even at high rates.
        let scale = if self.phase == 0 {
            frames.min(64) as f32 / 64.0
        } else {
            0.0
        };
        match mode {
            Mode::Peak => return 0.0,
            Mode::K(_) => {
                self.last = (2.0 * self.z2).sqrt();
                self.z1 += 1e-20 * scale;
                self.z2 += 1e-20 * scale;
                return self.last;
            }
            Mode::Vu(_) => self.z2 += 1e-10 * scale,
            Mode::Ppm { .. } => {
                self.z1 += 1e-10 * scale;
                self.z2 += 1e-10 * scale;
            }
        }
        if frames < 4 && self.phase as usize >= frames {
            self.last
        } else {
            maximum
        }
    }

    // Advance to the level at the *end* of a gap. Complete at most two
    // partial groups sample by sample. Long gaps never run a loop per frame.
    pub fn idle(&mut self, mode: Mode, mut frames: u64) -> f32 {
        if matches!(mode, Mode::Peak) {
            return 0.0;
        }
        self.begin(mode);
        while self.phase != 0 && frames != 0 {
            self.feed(mode, 0.0);
            frames -= 1;
        }
        if frames >= 4 {
            (self.z1, self.z2) = mode.silence().advance(frames / 4, self.z1, self.z2);
        }
        if self.phase == 0 {
            self.last = match mode {
                Mode::K(_) => (2.0 * self.z2).sqrt(),
                Mode::Vu(_) => (1.5 * 1.571) * self.z2.max(0.0),
                Mode::Ppm { gain, .. } => gain * (self.z1 + self.z2),
                Mode::Peak => 0.0,
            };
        }
        for _ in 0..frames % 4 {
            self.feed(mode, 0.0);
        }
        self.last
    }
}

// Matrix powers by squaring. At most 62 iterations for a u64 frame count.
struct Matrix(f64, f64, f64, f64);

impl Matrix {
    fn advance(mut self, mut groups: u64, x: f32, y: f32) -> (f32, f32) {
        let (mut x, mut y) = (f64::from(x), f64::from(y));
        while groups > 0 {
            let Matrix(a, b, c, d) = self;
            if groups & 1 != 0 {
                (x, y) = (a * x + b * y, c * x + d * y);
            }
            self = Matrix(a * a + b * c, b * (a + d), c * (a + d), c * b + d * d);
            groups >>= 1;
        }
        let flush = |v: f64| if v.abs() < 1e-30 { 0.0 } else { v as f32 };
        (flush(x), flush(y))
    }
}
