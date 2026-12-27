// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-channel filters for offline analysis. No change of programme rate.
use std::f64::consts::PI;

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    // Bilinear transform, prewarped separately for each pole pair.
    fn new(rate: f64, hz: f64, q: f64, shelf: Option<(f64, f64)>) -> Self {
        let k = (PI * hz / rate).tan();
        let u = k / q;
        let v = k * k;
        let d = 1.0 + u + v;
        let b = match shelf {
            Some((high, mid)) => [
                (high + mid * u + v) / d,
                2.0 * (v - high) / d,
                (high - mid * u + v) / d,
            ],
            // BS.1770 RLB high-pass has a unit leading coefficient.
            None => [1.0, -2.0, 1.0],
        };
        Self {
            b,
            a: [2.0 * (v - 1.0) / d, (1.0 - u + v) / d],
            z: [0.0; 2],
        }
    }

    fn apply(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    // Avoid denormal states in long digital silence. The cutoff is far
    // below even the smallest f32 input. Check on our clock, never the host's.
    fn flush(&mut self) {
        if self.z.iter().all(|v| v.abs() < 1e-100) {
            self.z = [0.0; 2];
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct KWeight {
    shelf: Biquad,
    high_pass: Biquad,
}

impl KWeight {
    pub fn new(rate: u32) -> Self {
        // Inverse bilinear transform of the two digital filters at 48 kHz,
        // ITU-R BS.1770-4 Annex 1, Tables 1 and 2. See loudness-03.md.
        let rate = f64::from(rate);
        Self {
            shelf: Biquad::new(
                rate,
                1681.9744509555323,
                0.7071752369554193,
                Some((1.5848647011308554, 1.2587209302325613)),
            ),
            high_pass: Biquad::new(rate, 38.13547087611304, 0.5003270373250421, None),
        }
    }

    pub fn reset(&mut self) {
        self.shelf.z = [0.0; 2];
        self.high_pass.z = [0.0; 2];
    }

    pub fn at_rest(&self) -> bool {
        self.shelf.z == [0.0; 2] && self.high_pass.z == [0.0; 2]
    }

    pub fn apply(&mut self, x: f64) -> f64 {
        self.high_pass.apply(self.shelf.apply(x))
    }

    pub fn flush(&mut self) {
        self.shelf.flush();
        self.high_pass.flush();
    }
}

// 4x interpolation. Integer phase is measured directly. The other phases
// sample a 64-tap Blackman-windowed sinc centred at 31 + p/4 in the delay
// line. Each phase has unit DC gain. No audio is sent to a resampler.
const TAPS: usize = 64;
pub(super) struct Interpolator([[f64; 3]; TAPS]);

impl Interpolator {
    pub fn new() -> Self {
        let mut taps = [[0.0; 3]; TAPS];
        let radius = (TAPS / 2) as f64;
        for phase in 0..3 {
            let centre = radius - 1.0 + (phase + 1) as f64 / 4.0;
            let mut sum = 0.0;
            for (i, row) in taps.iter_mut().enumerate() {
                let x = PI * (i as f64 - centre);
                let w = 0.42 + 0.5 * (x / radius).cos() + 0.08 * (2.0 * x / radius).cos();
                row[phase] = w * x.sin() / x;
                sum += row[phase];
            }
            for row in &mut taps {
                row[phase] /= sum;
            }
        }
        Self(taps)
    }
}

pub(super) struct Peaks {
    history: [f64; 2 * TAPS],
    cursor: usize,
    pending: usize,
    sample: f64,
    interpolated: f64,
}

impl Peaks {
    pub fn new() -> Self {
        Self {
            history: [0.0; 2 * TAPS],
            cursor: 0,
            pending: 0,
            sample: 0.0,
            interpolated: 0.0,
        }
    }

    pub fn push(&mut self, x: f64, filter: &Interpolator) {
        if x != 0.0 {
            self.sample = self.sample.max(x.abs());
            self.pending = TAPS;
        } else if self.pending == 0 {
            return;
        }
        // Mirrored ring provides a contiguous FIR window at every offset.
        self.history[self.cursor] = x;
        self.history[self.cursor + TAPS] = x;
        self.cursor = (self.cursor + 1) % TAPS;
        self.pending -= 1;
        let mut a = 0.0;
        let mut b = 0.0;
        let mut c = 0.0;
        for (v, h) in self.history[self.cursor..].iter().zip(&filter.0) {
            a += v * h[0];
            b += v * h[1];
            c += v * h[2];
        }
        self.interpolated = self.interpolated.max(a.abs()).max(b.abs()).max(c.abs());
    }

    pub fn silence(&mut self, frames: u64, filter: &Interpolator) {
        // Once the last nonzero tap leaves, push(0) is a no-op. Never
        // discard a contribution across a short gap or a block boundary.
        for _ in 0..frames.min(self.pending as u64) {
            self.push(0.0, filter);
        }
    }

    pub fn finish(&mut self, filter: &Interpolator) -> (f64, f64) {
        // Zero-extension resolves peaks around the last sample without
        // contributing any frames to the loudness windows.
        self.silence(self.pending as u64, filter);
        (self.sample, self.sample.max(self.interpolated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reproduces_bs1770_coefficients_at_48_khz() {
        let k = KWeight::new(48000);
        let expected = [
            1.53512485958697,
            -2.69169618940638,
            1.19839281085285,
            -1.69065929318241,
            0.73248077421585,
            1.0,
            -2.0,
            1.0,
            -1.99004745483398,
            0.99007225036621,
        ];
        let actual = [k.shelf, k.high_pass]
            .into_iter()
            .flat_map(|f| f.b.into_iter().chain(f.a));
        for (x, y) in actual.zip(expected) {
            assert!((x - y).abs() < 1e-12, "{x} vs {y}");
        }
    }

    #[test]
    fn fractional_phases_track_a_tone_at_the_top_of_the_audio_band() {
        let filter = Interpolator::new();
        for rate in [44100.0, 48000.0, 96000.0] {
            let omega = 2.0 * PI * 20000.0 / rate;
            for phase in 0..3 {
                let centre = (TAPS / 2 - 1) as f64 + (phase + 1) as f64 / 4.0;
                let (mut real, mut imag) = (0.0, 0.0);
                for (i, row) in filter.0.iter().enumerate() {
                    let angle = omega * (i as f64 - centre);
                    real += row[phase] * angle.cos();
                    imag += row[phase] * angle.sin();
                }
                assert!((real - 1.0).abs() < 0.001 && imag.abs() < 0.001);
            }
        }
    }
}
