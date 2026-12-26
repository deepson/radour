// SPDX-License-Identifier: GPL-3.0-or-later
//! About 5 ms per column. Published by the WAV writer, never by the RT callback.
use super::{Acquire, AtomicU32, Release};

pub fn peak_step(rate: u32) -> usize {
    (rate as usize / 200).max(1)
}

pub(super) struct Peaks {
    values: Box<[AtomicU32]>,
    max: AtomicU32,
    step: usize,
}

impl Peaks {
    pub fn new(rate: u32) -> Self {
        let step = peak_step(rate);
        let count = (rate as usize * 180).div_ceil(step);
        Self {
            values: (0..count).map(|_| AtomicU32::new(0)).collect(),
            max: AtomicU32::new(0),
            step,
        }
    }
    pub fn add(&self, start: usize, mut data: &[f32]) {
        let mut frame = start;
        let mut peak = self.highest();
        while !data.is_empty() {
            let size = data.len().min(self.step - frame % self.step);
            let bin = &self.values[frame / self.step];
            let prev = f32::from_bits(bin.load(Acquire));
            let value = data[..size].iter().fold(prev, |m, v| m.max(v.abs()));
            peak = peak.max(value);
            bin.store(value.to_bits(), Release);
            frame += size;
            data = &data[size..];
        }
        self.max.store(peak.to_bits(), Release);
    }
    pub fn highest(&self) -> f32 {
        f32::from_bits(self.max.load(Acquire))
    }
    pub fn read(&self, first_frame: usize, count: usize) -> Vec<f32> {
        let first = first_frame.saturating_add(self.step / 2) / self.step;
        self.values
            .iter()
            .skip(first)
            .take(count)
            .map(|v| f32::from_bits(v.load(Acquire)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peaks_survive_split_bins_and_wraparound_of_the_pcm_queue() {
        let p = Peaks::new(8000);
        p.add(0, &[-0.8; 33]);
        p.add(33, &[0.2; 7]);
        p.add(40, &[0.55; 77]);
        p.add(117, &[-1.2; 4]);
        assert_eq!(p.read(0, 4), vec![0.8, 0.55, 1.2, 1.2]);
        assert_eq!(p.highest(), 1.2);
        assert!(p.read(8000 * 180, 2).is_empty());
    }
}
