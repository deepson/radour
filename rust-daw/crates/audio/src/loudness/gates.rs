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
    fn reset(&mut self) {
        self.last = 0.0;
        self.max = 0.0;
        self.powers.clear();
    }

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

    pub fn range(&mut self) -> Option<f64> {
        // Short-term history already excludes windows at or below -70 LUFS.
        let powers = &mut self.powers;
        if powers.is_empty() {
            return None;
        }
        let threshold = mean(powers) / 100.0;
        powers.retain(|&x| x > threshold);
        // Nearest cumulative count, as in the FFmpeg histogram. A tiny
        // sample can round down to rank zero. Use the first actual value
        // there, never the (unobserved) relative threshold.
        let rank = |q: f64| {
            let count = (powers.len() as f64 * q).round() as usize;
            count.saturating_sub(1)
        };
        // Exact order statistics in linear time. The integrated gate and
        // normalization use a different history that stays in input order.
        let (low, high) = (rank(0.10), rank(0.95));
        if low == high {
            return Some(0.0);
        }
        let (prefix, hi, _) = powers.select_nth_unstable_by(high, f64::total_cmp);
        let (_, lo, _) = prefix.select_nth_unstable_by(low, f64::total_cmp);
        Some(10.0 * (*hi / *lo).log10())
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

// Round absolute 100 ms boundaries to the nearest frame without
// multiplying the stream length by its sample rate or losing time.
fn next_hop(rate: u32, remainder: &mut u32) -> u32 {
    let rounded = rate + *remainder;
    *remainder = rounded % 10;
    rounded / 10
}

impl Rolling {
    pub fn new(rate: u32) -> Self {
        let mut remainder = 5;
        Self {
            rate,
            next: next_hop(rate, &mut remainder),
            remainder,
            current: Segment::default(),
            recent: VecDeque::with_capacity(SHORT_TERM),
        }
    }

    fn reset(&mut self) {
        self.remainder = 5;
        self.next = next_hop(self.rate, &mut self.remainder);
        self.current = Segment::default();
        self.recent.clear();
    }

    fn remaining(&self) -> u32 {
        self.next - self.current.frames
    }

    // Inverse of floor((index * rate + 5) / 10). Up to u64::MAX frames,
    // the count fits in u64, but the intermediate product need not.
    fn completed(&self, frames: u64) -> u64 {
        ((u128::from(frames) * 10 + 4) / u128::from(self.rate)) as u64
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
        self.next = next_hop(self.rate, &mut self.remainder);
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

    pub fn reset(&mut self) {
        self.rolling.reset();
        self.momentary.reset();
        self.short_term.reset();
    }

    pub fn remaining(&self) -> u32 {
        self.rolling.remaining()
    }

    // Interval lengths for a non-mutating check of IIR decay. Match
    // Rolling::push, starting partway through the current interval.
    pub fn hop_lengths(&self) -> impl Iterator<Item = u32> {
        let rate = self.rolling.rate;
        let mut phase = self.rolling.remainder;
        std::iter::once(self.remaining())
            .chain(std::iter::repeat_with(move || next_hop(rate, &mut phase)))
    }

    pub fn has_energy(&self) -> bool {
        self.rolling.current.sum != 0.0 || self.rolling.recent.iter().any(|s| s.sum != 0.0)
    }

    // A window of width w first exists at hop w. Reserving by completed
    // windows avoids allocating both histories on the very first sample.
    fn counts(&self, frames: u64) -> [u64; 2] {
        let n = self.rolling.completed(frames);
        [MOMENTARY, SHORT_TERM].map(|width| n.saturating_sub(width as u64 - 1))
    }

    pub fn preallocate(&mut self, frames: u64) -> Result<(), LoudnessError> {
        let counts = self.counts(frames);
        for (window, total) in [&mut self.momentary, &mut self.short_term]
            .into_iter()
            .zip(counts)
        {
            let n = usize::try_from(total).map_err(|_| LoudnessError::HistoryFull)?;
            window
                .powers
                .try_reserve_exact(n.saturating_sub(window.powers.len()))
                .map_err(|_| LoudnessError::HistoryFull)?;
        }
        Ok(())
    }

    // Reserve before consuming any part of the block. The number of
    // populated windows can be smaller than the number of grid positions.
    pub fn reserve(&mut self, start: u64, end: u64) -> Result<(), LoudnessError> {
        let [m0, s0] = self.counts(start);
        let [m1, s1] = self.counts(end);
        for (window, n) in [
            (&mut self.momentary, m1 - m0),
            (&mut self.short_term, s1 - s0),
        ] {
            let n = usize::try_from(n).map_err(|_| LoudnessError::HistoryFull)?;
            window
                .powers
                .try_reserve(n)
                .map_err(|_| LoudnessError::HistoryFull)?;
        }
        Ok(())
    }

    // Four seconds replace even a partial hop plus every entry of the
    // 30-hop ring. The pending IIR decay is handled separately.
    pub fn clear_frames(&self) -> u64 {
        (SHORT_TERM as u64 / 10 + 1) * u64::from(self.rolling.rate)
    }

    // Only valid once the K filters are exactly at rest. After the ring
    // is clear a whole second is a no-op: ten empty hops of the same
    // lengths, in the same order, including for fractional clocks.
    pub fn silence(&mut self, mut frames: u64) {
        let rate = u64::from(self.rolling.rate);
        frames = frames.min(self.clear_frames() + frames % rate);
        while frames > 0 {
            let n = frames.min(u64::from(self.remaining())) as u32;
            self.rolling.current.frames += n - 1;
            self.push(0.0);
            frames -= u64::from(n);
        }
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
        let mut powers = Window {
            powers: (1..=20).rev().map(f64::from).collect(),
            ..Window::default()
        };
        assert_eq!(powers.range(), Some(10.0 * (19.0_f64 / 2.0).log10()));
    }

    #[test]
    fn exact_range_matches_sort_including_ties_and_gate_transitions() {
        for n in (1..=241).chain([800, 35971, 107971]) {
            let mut powers: Vec<_> = (0..n)
                .map(|i| match i % 7 {
                    0 => 0.0001,
                    1 | 2 => 0.25,
                    3 => 1.0,
                    _ => f64::from((103 * i + 97) % 719 + 1) / 720.0,
                })
                .collect();
            let mut window = Window {
                powers: powers.clone(),
                ..Window::default()
            };
            let threshold = mean(&powers) / 100.0;
            powers.retain(|&x| x > threshold);
            powers.sort_unstable_by(f64::total_cmp);
            let at = |q: f64| {
                let count = (powers.len() as f64 * q).round() as usize;
                powers[count.saturating_sub(1)]
            };
            let expected = 10.0 * (at(0.95) / at(0.10)).log10();
            assert_eq!(
                window.range().unwrap().to_bits(),
                expected.to_bits(),
                "n={n}"
            );
        }
    }

    #[test]
    fn capacity_counts_include_exactly_the_completed_windows() {
        for rate in [8000, 8001, 11025, 44100, 47999, 96000, 384000] {
            let windows = Windows::new(rate);
            for tick in (1..=80u64).chain([36000, 864000]) {
                let boundary = (tick * u64::from(rate) + 5) / 10;
                let at = |n: u64| [n.saturating_sub(3), n.saturating_sub(29)];
                assert_eq!(windows.counts(boundary - 1), at(tick - 1));
                assert_eq!(windows.counts(boundary), at(tick));
                assert_eq!(windows.counts(boundary + 1), at(tick));
            }
        }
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
