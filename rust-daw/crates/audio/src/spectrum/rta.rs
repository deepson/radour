// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * Rust adaptation of Ardour 9.8 DSP::PerceptualAnalyzer and Radour's
 * tools/lab/engine/rta.inc.h. Original code is GPL-2.0-or-later.
 * https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/dsp_filter.cc#L574-L875
 * Copyright (C) 2016-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2016-2018, 2025 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2004-2018 Fons Adriaensen <fons@linuxaudio.org>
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
//! Perceptual real-time spectrum analysis for a worker reading copied PCM.
use super::{
    Block, Layout, SpectrumError,
    fft::{Complex, Fft},
};
use serde::Serialize;
use std::f64::consts::TAU;

const SIZE: usize = 512;
const HOP: usize = SIZE / 2;
/// One published native RTA frame for every 2048 audio frames.
pub const RTA_STEP: usize = 2048;

// Binary attenuation keeps the delay line finite on full-range Float32
// input. It is undone in f64 before smoothing and does not change gain.
const SCALE: f32 = 1.0 / 4294967296.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RtaSpeed {
    Rapid,
    Fast,
    #[default]
    Moderate,
    Slow,
    Noise,
}

impl RtaSpeed {
    fn alpha(self, rate: u32) -> f64 {
        let seconds = match self {
            Self::Rapid => 0.03,
            Self::Fast => 0.08,
            Self::Moderate => 0.2,
            Self::Slow => 2.0,
            Self::Noise => 20.0,
        };
        f64::from(1.0 - 0.1_f32.powf(HOP as f32 / (rate as f32 * seconds)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RtaWarp {
    Bark,
    #[default]
    Medium,
    High,
}

impl RtaWarp {
    fn factor(self, rate: u32) -> f32 {
        match self {
            Self::Bark => 0.8517 * (65.83e-6 * rate as f32).atan().sqrt() - 0.1916,
            Self::Medium => 0.9,
            Self::High => 0.95,
        }
    }
}

/// Zero-copy view of the latest complete RTA step. The two traces are
/// maxima over channels in tenths of a decibel, clipped to [-1500, 600].
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct RtaFrame<'a> {
    /// Exclusive audio-frame position since initialization or reset.
    pub end: u64,
    pub hz: &'a [f32],
    /// Native RTA display trace, corrected for bandwidth.
    pub tenths: &'a [i16],
    /// Same measurement without the bandwidth correction.
    pub flat_tenths: &'a [i16],
}

#[derive(Clone)]
struct Channel {
    input: [f32; HOP],
    delay: [f32; SIZE + 1],
    power: [f64; SIZE + 1],
}

impl Channel {
    const EMPTY: Self = Self {
        input: [0.0; HOP],
        delay: [0.0; SIZE + 1],
        power: [0.0; SIZE + 1],
    };

    // Four successive inputs traverse the same chain of all-pass sections.
    // Preserve the f32 operation order of PerceptualAnalyzer::process.
    fn warp(&mut self, w: f32) {
        for &[x0, x1, x2, x3] in self.input.as_chunks::<4>().0 {
            let mut a = self.delay[0];
            let mut b = (x0 + 1e-20) * SCALE;
            let mut c = (x1 - 1e-20) * SCALE;
            let mut d = (x2 + 1e-20) * SCALE;
            let mut z = (x3 - 1e-20) * SCALE;
            self.delay[0] = z;
            for [s1, s2, s3, s4] in self.delay[1..].as_chunks_mut::<4>().0 {
                a += w * (b - *s1);
                b += w * (c - a);
                c += w * (d - b);
                z = d + w * (z - c);
                d = std::mem::replace(s1, z);
                d += w * (a - *s2);
                a += w * (b - d);
                b += w * (c - a);
                z = c + w * (z - b);
                c = std::mem::replace(s2, z);
                c += w * (d - *s3);
                d += w * (a - c);
                a += w * (b - d);
                z = b + w * (z - a);
                b = std::mem::replace(s3, z);
                b += w * (c - *s4);
                c += w * (d - b);
                d += w * (a - c);
                z = a + w * (z - d);
                a = std::mem::replace(s4, z);
            }
        }
    }

    fn process(&mut self, fft: &mut Fft, w: f32, alpha: f64) {
        self.warp(w);
        let bins = fft.execute(|i| self.delay[i]);
        let gain = 4.0 / (SIZE as f64 * f64::from(SCALE)).powi(2);
        for i in 0..=HOP {
            // The complex transform already contains the conjugate mirror.
            // Use circular indexing for the four neighbours at each edge.
            let at = |d: isize| bins[i.wrapping_add_signed(d) & (SIZE - 1)];
            let interpolate = |part: fn(Complex) -> f64| {
                let v = |offset| part(at(offset));
                let even = v(0) - 0.677014 * (v(-1) + v(1)) + 0.195602 * (v(-2) + v(2))
                    - 0.019420 * (v(-3) + v(3))
                    + 0.000741 * (v(-4) + v(4));
                let odd = 0.908040 * (v(0) - v(1)) - 0.409037 * (v(-1) - v(2))
                    + 0.071556 * (v(-2) - v(3))
                    - 0.004085 * (v(-3) - v(4));
                (even, odd)
            };
            let (re, half_re) = interpolate(|x| x.re);
            let (im, half_im) = interpolate(|x| x.im);
            let update = |p: &mut f64, a: f64, b: f64| {
                let power = gain * (a * a + b * b) + 1e-20;
                *p += alpha * (power - *p);
            };
            update(&mut self.power[2 * i], re, im);
            if i != HOP {
                update(&mut self.power[2 * i + 1], half_re, half_im);
            }
        }
    }
}

struct Axis {
    first: usize,
    hz: Vec<f32>,
    correction: [f32; SIZE + 1],
    tenths: Vec<i16>,
    flat: Vec<i16>,
}

impl Axis {
    fn configure(&mut self, rate: u32, factor: f32) {
        self.hz.clear();
        self.tenths.clear();
        self.flat.clear();
        let w = -f64::from(factor);
        let mut scale = [0.0_f32; SIZE + 1];
        for (i, f) in scale.iter_mut().enumerate() {
            let angle = TAU * 0.5 * i as f64 / SIZE as f64;
            let y = (1.0 - w * w) * angle.sin();
            let x = (1.0 + w * w) * angle.cos() - 2.0 * w;
            *f = (y.atan2(x) / TAU).abs() as f32;
            let hz = *f * rate as f32;
            if i > 0 && (15.0..=22000.0).contains(&hz) {
                if self.hz.is_empty() {
                    self.first = i;
                }
                self.hz.push(hz);
                self.tenths.push(-1500);
                self.flat.push(-1500);
            }
        }
        for i in 1..SIZE {
            self.correction[i] = 30.0 * (scale[i + 1] - scale[i - 1]) / scale[i];
        }
        self.correction[SIZE] = self.correction[SIZE - 1];
    }

    fn capture(&mut self, channels: &[Channel]) {
        let tenths = |power: f64| (100.0 * power.log10()).round().clamp(-1500.0, 600.0) as i16;
        for i in 0..self.hz.len() {
            let bin = self.first + i;
            let power = channels
                .iter()
                .map(|ch| ch.power[bin])
                .fold(0.0_f64, f64::max)
                + 1e-30;
            self.tenths[i] = tenths(power / f64::from(self.correction[bin]));
            self.flat[i] = tenths(power);
        }
    }
}

/// A continuous stream for a route or master, with independent per-channel
/// detector states. No skipped audio or implicit padding at block boundaries.
pub struct Rta {
    layout: Layout,
    rate: u32,
    frames: u64,
    speed: RtaSpeed,
    warp: RtaWarp,
    factor: f32,
    alpha: f64,
    channels: Vec<Channel>,
    fft: Fft,
    axis: Axis,
}

impl Rta {
    pub fn new(
        rate: u32,
        channels: u16,
        speed: RtaSpeed,
        warp: RtaWarp,
    ) -> Result<Self, SpectrumError> {
        Self::create(rate, channels, None, speed, warp)
    }

    pub fn for_channel(
        rate: u32,
        channels: u16,
        channel: u16,
        speed: RtaSpeed,
        warp: RtaWarp,
    ) -> Result<Self, SpectrumError> {
        Self::create(rate, channels, Some(channel), speed, warp)
    }

    fn create(
        rate: u32,
        channels: u16,
        channel: Option<u16>,
        speed: RtaSpeed,
        warp: RtaWarp,
    ) -> Result<Self, SpectrumError> {
        let layout = Layout::new(rate, channels, channel)?;
        if layout.count > 16 {
            return Err(SpectrumError::InvalidChannelCount);
        }
        let factor = warp.factor(rate);
        let mut axis = Axis {
            first: 0,
            hz: Vec::with_capacity(SIZE),
            correction: [0.0; SIZE + 1],
            tenths: Vec::with_capacity(SIZE),
            flat: Vec::with_capacity(SIZE),
        };
        axis.configure(rate, factor);
        Ok(Self {
            layout,
            rate,
            frames: 0,
            speed,
            warp,
            factor,
            alpha: speed.alpha(rate),
            channels: vec![Channel::EMPTY; layout.count],
            fft: Fft::new(SIZE),
            axis,
        })
    }

    /// Changing the controls starts a fresh analyzer, as in console.spectrum.
    pub fn configure(&mut self, speed: RtaSpeed, warp: RtaWarp) {
        if self.speed != speed || self.warp != warp {
            self.speed = speed;
            self.alpha = speed.alpha(self.rate);
            self.warp = warp;
            self.factor = warp.factor(self.rate);
            self.axis.configure(self.rate, self.factor);
            self.reset();
        }
    }

    /// Clear all signal history before connecting a different analysis tap.
    pub fn reset(&mut self) {
        self.frames = 0;
        self.channels.fill(Channel::EMPTY);
    }

    /// Return the number of complete new RTA frames. To collect every trace
    /// call with at most [RTA_STEP] input frames at a time.
    pub fn push_interleaved(&mut self, input: &[f32]) -> Result<usize, SpectrumError> {
        self.push(Block::Interleaved(input))
    }

    pub fn push_planar(&mut self, input: &[&[f32]]) -> Result<usize, SpectrumError> {
        self.push(Block::Planar(input))
    }

    fn push(&mut self, block: Block<'_>) -> Result<usize, SpectrumError> {
        let frames = block.validate(self.layout, self.frames)?;
        let mut offset = 0;
        let mut produced = 0;
        while offset < frames {
            let filled = (self.frames % HOP as u64) as usize;
            let len = (frames - offset).min(HOP - filled);
            for (c, ch) in self.channels.iter_mut().enumerate() {
                block.copy(self.layout, c, offset, &mut ch.input[filled..filled + len]);
                if filled + len == HOP {
                    ch.process(&mut self.fft, -self.factor, self.alpha);
                }
            }
            offset += len;
            self.frames += len as u64;
            if self.frames.is_multiple_of(RTA_STEP as u64) {
                self.axis.capture(&self.channels);
                produced += 1;
            }
        }
        Ok(produced)
    }

    pub fn latest(&self) -> Option<RtaFrame<'_>> {
        let end = self.frames - self.frames % RTA_STEP as u64;
        (end > 0).then_some(RtaFrame {
            end,
            hz: &self.axis.hz,
            tenths: &self.axis.tenths,
            flat_tenths: &self.axis.flat,
        })
    }
}
