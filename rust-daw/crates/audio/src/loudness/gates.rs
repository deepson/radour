// SPDX-License-Identifier: GPL-3.0-or-later
//! ITU-R BS.1770 block energies and EBU Tech 3342 loudness range.
use super::LoudnessError;
use std::collections::VecDeque;

const OFFSET: f64 = -0.691;
pub(super) const GATE_LUFS: f64 = -70.0;

fn absolute_threshold() -> f64 {
    10.0_f64.powf((GATE_LUFS - OFFSET) / 10.0)
}

pub(super) fn loudness(power: f64) -> Option<f64> {
    (power > 0.0).then(|| OFFSET + 10.0 * power.log10())
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

#[derive(Default)]
struct Segment {
    frames: u32,
    sum: f64,
}

#[derive(Default)]
pub(super) struct Window {
    last: f64,
    max: f64,
    pub(super) powers: Vec<f64>,
}

impl Window {
    fn measure(&mut self, power: f64, threshold: f64) {
        self.last = power;
        self.max = self.max.max(self.last);
        if self.last > threshold {
            self.powers.push(self.last);
        }
    }

    pub fn last(&self) -> Option<f64> {
        loudness(self.last)
    }

    pub fn max(&self) -> Option<f64> {
        loudness(self.max)
    }

    pub fn integrated(&self) -> Option<f64> {
        let above = |threshold: f64| {
            let mut sum = 0.0;
            let mut n = 0_usize;
            for &power in &self.powers {
                if power > threshold {
                    sum += power;
                    n += 1;
                }
            }
            (n > 0).then(|| sum / n as f64)
        };
        let gate = absolute_threshold();
        let relative = above(gate)? / 10.0;
        loudness(above(gate.max(relative))?)
    }

    pub fn range(self) -> Option<f64> {
        // Short-term history already excludes windows at or below -70 LUFS.
        let mut powers = self.powers;
        if powers.is_empty() {
            return None;
        }
        let threshold = mean(&powers) / 100.0;
        powers.retain(|&x| x > threshold);
        powers.sort_unstable_by(f64::total_cmp);
        // Nearest cumulative count, as in the FFmpeg histogram. A tiny
        // sample can round down to rank zero. Use the first actual value
        // there, never the (unobserved) relative threshold.
        let at = |q: f64| {
            let count = (powers.len() as f64 * q).round() as usize;
            powers[count.saturating_sub(1)]
        };
        Some(10.0 * (at(0.95) / at(0.10)).log10())
    }
}

pub(super) const MOMENTARY: usize = 4;
pub(super) const SHORT_TERM: usize = 30;

/// Shared fixed-size rolling clock for both the streamed profile and the
/// integrated meter. Only the latter needs a history of gated powers.
pub(super) struct Rolling {
    rate: u32,
    remainder: u32,
    next: u32,
    current: Segment,
    recent: VecDeque<Segment>,
}

impl Rolling {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            remainder: (rate + 5) % 10,
            next: (rate + 5) / 10,
            current: Segment::default(),
            recent: VecDeque::with_capacity(SHORT_TERM),
        }
    }

    pub fn power(&self, width: usize) -> f64 {
        if self.recent.len() < width {
            return 0.0;
        }
        // Recompute from at most 30 segments, avoiding cancellation when
        // a loud transient leaves the window. Segment lengths can differ.
        let mut frames = 0;
        let mut sum = 0.0;
        for s in self.recent.iter().rev().take(width) {
            frames += s.frames;
            sum += s.sum;
        }
        sum / f64::from(frames)
    }

    pub fn push(&mut self, power: f64) -> bool {
        self.current.sum += power;
        self.current.frames += 1;
        if self.current.frames < self.next {
            return false;
        }
        // Round each absolute 100 ms boundary to the nearest frame without
        // multiplying the stream length by its sample rate or losing time.
        let rounded = self.rate + self.remainder;
        self.next = rounded / 10;
        self.remainder = rounded % 10;
        if self.recent.len() == SHORT_TERM {
            self.recent.pop_front();
        }
        self.recent.push_back(std::mem::take(&mut self.current));
        true
    }
}

pub(super) struct Windows {
    rolling: Rolling,
    threshold: f64,
    pub momentary: Window,
    pub short_term: Window,
}

impl Windows {
    pub fn new(rate: u32) -> Self {
        Self {
            rolling: Rolling::new(rate),
            threshold: absolute_threshold(),
            momentary: Window::default(),
            short_term: Window::default(),
        }
    }

    // Reserve before consuming any part of the block. The first interval
    // might already be nearly complete, all others span >= floor(rate/10).
    pub fn reserve(&mut self, frames: usize) -> Result<(), LoudnessError> {
        let additional = frames / (self.rolling.rate / 10) as usize + 1;
        for window in [&mut self.momentary, &mut self.short_term] {
            window
                .powers
                .try_reserve(additional)
                .map_err(|_| LoudnessError::HistoryFull)?;
        }
        Ok(())
    }

    pub fn push(&mut self, power: f64) -> bool {
        if !self.rolling.push(power) {
            return false;
        }
        // A later gain can bring quiet windows above the absolute gate.
        // Retain every positive 400 ms power for two-pass normalization.
        self.momentary.measure(self.rolling.power(MOMENTARY), 0.0);
        self.short_term
            .measure(self.rolling.power(SHORT_TERM), self.threshold);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_gates_work_in_linear_energy_with_independent_thresholds() {
        // The middle value passes the -20 LU gate, but misses -10 LU.
        // The last one is above -70 LUFS and misses both relative gates.
        let window = || Window {
            powers: vec![1.0, 0.02, 0.0001],
            ..Window::default()
        };
        assert_eq!(window().integrated(), Some(OFFSET));
        assert_eq!(window().range(), Some(10.0 * 50.0_f64.log10()));
    }

    #[test]
    fn relative_threshold_is_computed_after_the_absolute_gate() {
        let mut windows = Windows::new(8000);
        for _ in 0..80000 {
            windows.push(windows.threshold * 0.5);
        }
        assert_eq!(windows.momentary.powers.len(), 97);
        assert_eq!(windows.momentary.integrated(), None);
        assert!(windows.short_term.powers.is_empty());
        for _ in 0..8000 {
            windows.push(windows.threshold * 1.9);
        }
        assert_eq!(windows.momentary.powers.len(), 107);
        let mut surviving = windows.momentary.powers.clone();
        surviving.retain(|&x| x > windows.threshold);
        assert_eq!(surviving.len(), 9);
        assert_eq!(windows.momentary.integrated(), loudness(mean(&surviving)));
        assert!(windows.short_term.powers.is_empty());
    }

    #[test]
    fn range_uses_the_cumulative_count_at_each_percentile() {
        let powers = Window {
            powers: (1..=20).rev().map(f64::from).collect(),
            ..Window::default()
        };
        assert_eq!(powers.range(), Some(10.0 * (19.0_f64 / 2.0).log10()));
    }

    #[test]
    fn fractional_clocks_track_absolute_time_without_drift() {
        for rate in [8001, 11025, 47999] {
            let mut windows = Windows::new(rate);
            let mut ticks = 0;
            for frame in 1..=20 * rate {
                if windows.push(1.0) {
                    ticks += 1;
                    assert_eq!(frame, (ticks * rate + 5) / 10);
                }
            }
            assert_eq!(ticks, 200);
            assert_eq!(windows.momentary.powers.len(), 197);
            assert_eq!(windows.short_term.powers.len(), 171);
            assert_eq!(windows.momentary.integrated(), Some(OFFSET));
            assert_eq!(windows.short_term.range(), Some(0.0));
        }
    }
}
