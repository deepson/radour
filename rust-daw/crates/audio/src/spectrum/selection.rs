// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * SelectionFFT and Ardour 9.8 analysis_window.cc, fft_graph.cc and
 * fft_result.cc. Original Ardour code is GPL-2.0-or-later.
 * https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour
 * Copyright (C) 2006-2009 David Robillard <d@drobilla.net>
 * Copyright (C) 2006-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2006 Sampo Savolainen <v2@iki.fi>
 * Copyright (C) 2007 Doug McLain <doug@nostar.net>
 * Copyright (C) 2009-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2014-2017 Robin Gareus <robin@gareus.org>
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
//! Non-overlapping windows and unsmoothed, linear-power channel averaging.
use super::{Block, Layout, SpectrumError, fft::Fft};
use serde::Serialize;
use std::f64::consts::TAU;

pub const SELECTION_SIZE: usize = 16384;
/// FFTResult excludes the last slot of its half-size array and Nyquist.
pub const SELECTION_BINS: usize = SELECTION_SIZE / 2 - 1;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SpectrumPeak {
    pub bin: usize,
    /// Centre of the strongest mean-power bin. No sub-bin interpolation.
    pub hz: f64,
    pub dbfs: f64,
}

/// Frequencies are bin * rate / size in Hz. All arrays include DC. Values
/// are tenths of a decibel with a floor of -2000 as in clip.spectrum.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpectrumReport {
    pub rate: u32,
    pub channels: u16,
    /// Original zero-based source channel, or all channels when absent.
    pub channel: Option<u16>,
    /// Total frames per channel, excluding zero padding at range ends.
    pub frames: u64,
    pub size: usize,
    /// Number of windows across all selected channels, including tails.
    pub windows: u64,
    pub min: Vec<i16>,
    pub mean: Vec<i16>,
    pub max: Vec<i16>,
    /// None when all means are at or below -200 dBFS.
    pub peak: Option<SpectrumPeak>,
}

#[derive(Clone, Copy)]
struct Power {
    min: f64,
    sum: f64,
    max: f64,
}

impl Power {
    const EMPTY: Self = Self {
        min: f64::INFINITY,
        sum: 0.0,
        max: 0.0,
    };

    fn add(&mut self, value: f64) {
        self.min = self.min.min(value);
        self.sum += value;
        self.max = self.max.max(value);
    }
}

fn tenths(power: f64) -> i16 {
    if power > 1e-20 {
        (100.0 * power.log10()).round() as i16
    } else {
        -2000
    }
}

struct Analysis {
    fft: Fft,
    hann: Vec<f32>,
    power: Vec<Power>,
}

impl Analysis {
    fn new() -> Self {
        let mut hann: Vec<f32> = (0..SELECTION_SIZE)
            .map(|i| 0.5 - 0.5 * (TAU * i as f64 / SELECTION_SIZE as f64).cos() as f32)
            .collect();
        let scale = 2.0 / hann.iter().copied().map(f64::from).sum::<f64>();
        for x in &mut hann {
            *x = (f64::from(*x) * scale) as f32;
        }
        Self {
            fft: Fft::new(SELECTION_SIZE),
            hann,
            power: vec![Power::EMPTY; SELECTION_BINS],
        }
    }

    fn window(&mut self, input: &[f32]) {
        let fft = self
            .fft
            .execute(|i| input.get(i).copied().unwrap_or(0.0) * self.hann[i]);
        for (total, bin) in self.power.iter_mut().zip(fft) {
            total.add(bin.power());
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Direct {
    /// Index among participating channels, not the physical port number.
    index: usize,
    length: u64,
    position: u64,
    short: bool,
}

#[derive(Clone, Copy, Default)]
enum Range {
    #[default]
    Empty,
    Stream,
    Windows(Direct),
}

/// One result row for one or more independent ranges. Push arbitrary PCM
/// blocks or use [Self::push_window] for channel-major playlist readers.
pub struct SelectionFft {
    layout: Layout,
    analysis: Analysis,
    pending: Vec<f32>,
    filled: usize,
    range: Range,
    report: SpectrumReport,
}

impl SelectionFft {
    /// Average powers of all input channels with equal weights.
    pub fn new(rate: u32, channels: u16) -> Result<Self, SpectrumError> {
        Self::create(rate, channels, None)
    }

    /// Analyze one zero-based channel without a downmix.
    pub fn for_channel(rate: u32, channels: u16, channel: u16) -> Result<Self, SpectrumError> {
        Self::create(rate, channels, Some(channel))
    }

    fn create(rate: u32, channels: u16, channel: Option<u16>) -> Result<Self, SpectrumError> {
        let layout = Layout::new(rate, channels, channel)?;
        Ok(Self {
            layout,
            analysis: Analysis::new(),
            pending: vec![0.0; layout.count * SELECTION_SIZE],
            filled: 0,
            range: Range::Empty,
            report: SpectrumReport {
                rate,
                channels,
                channel,
                frames: 0,
                size: SELECTION_SIZE,
                windows: 0,
                min: vec![-2000; SELECTION_BINS],
                mean: vec![-2000; SELECTION_BINS],
                max: vec![-2000; SELECTION_BINS],
                peak: None,
            },
        })
    }

    pub fn push_interleaved(&mut self, input: &[f32]) -> Result<(), SpectrumError> {
        self.push(Block::Interleaved(input))
    }

    pub fn push_planar(&mut self, input: &[&[f32]]) -> Result<(), SpectrumError> {
        self.push(Block::Planar(input))
    }

    fn push(&mut self, block: Block<'_>) -> Result<(), SpectrumError> {
        if matches!(self.range, Range::Windows(_)) {
            return Err(SpectrumError::MixedInput);
        }
        let frames = block.validate(self.layout, self.report.frames)?;
        let mut offset = 0;
        while offset < frames {
            self.range = Range::Stream;
            let n = (SELECTION_SIZE - self.filled).min(frames - offset);
            for (c, buffer) in self
                .pending
                .as_chunks_mut::<SELECTION_SIZE>()
                .0
                .iter_mut()
                .enumerate()
            {
                block.copy(
                    self.layout,
                    c,
                    offset,
                    &mut buffer[self.filled..self.filled + n],
                );
            }
            self.filled += n;
            if self.filled == SELECTION_SIZE {
                self.flush();
            }
            offset += n;
        }
        self.report.frames += frames as u64;
        Ok(())
    }

    fn flush(&mut self) {
        if self.filled != 0 {
            for buffer in self.pending.as_chunks::<SELECTION_SIZE>().0 {
                self.analysis.window(&buffer[..self.filled]);
                self.report.windows += 1;
            }
            self.filled = 0;
        }
    }

    /// Consume one complete FFT window or the final 1..16383 samples of
    /// a channel directly, with implicit zero padding and no staging copy.
    /// Submit every window of channel 0, then channel 1, etc., all covering
    /// the same length. In single-channel mode supply just that source's
    /// windows with its original index. Call [Self::end_range] between
    /// ranges. Do not mix this mode and streaming PCM within a range.
    pub fn push_window(&mut self, channel: u16, samples: &[f32]) -> Result<(), SpectrumError> {
        use SpectrumError::*;
        if samples.is_empty() || samples.len() > SELECTION_SIZE {
            return Err(BlockShape);
        }
        let physical = usize::from(channel);
        if !(self.layout.first..self.layout.first + self.layout.count).contains(&physical) {
            return Err(InvalidChannel);
        }
        let mut direct = match self.range {
            Range::Empty => Direct::default(),
            Range::Stream => return Err(MixedInput),
            Range::Windows(state) => state,
        };
        let index = physical - self.layout.first;
        if index != direct.index {
            if index != direct.index + 1 || direct.position == 0 || direct.position != direct.length
            {
                return Err(WindowOrder);
            }
            direct.index = index;
            direct.position = 0;
            direct.short = false;
        }
        if direct.short {
            return Err(WindowOrder);
        }
        let start = self.report.frames - direct.length + direct.position;
        let n = samples.len() as u64;
        let total = if index == 0 {
            self.report.frames.checked_add(n).ok_or(FrameOverflow)?
        } else {
            self.report.frames
        };
        total
            .checked_mul(self.layout.count as u64)
            .ok_or(FrameOverflow)?;
        direct.position = direct.position.checked_add(n).ok_or(FrameOverflow)?;
        direct.short = samples.len() != SELECTION_SIZE;
        if index == 0 {
            direct.length = direct.position;
        } else if direct.position > direct.length
            || (direct.short && direct.position != direct.length)
        {
            return Err(RangeLength);
        }
        if let Some(i) = samples.iter().position(|v| !v.is_finite()) {
            return Err(NonFiniteSample {
                frame: start + i as u64,
                channel,
            });
        }
        self.analysis.window(samples);
        self.report.frames = total;
        self.report.windows += 1;
        self.range = Range::Windows(direct);
        Ok(())
    }

    /// Zero-pad each pending stream channel once. The next range starts
    /// a new Hann window and contributes to the same row of statistics.
    pub fn end_range(&mut self) -> Result<(), SpectrumError> {
        if let Range::Windows(d) = self.range
            && (d.index + 1 != self.layout.count || d.position != d.length)
        {
            return Err(SpectrumError::RangeLength);
        }
        self.flush();
        self.range = Range::Empty;
        Ok(())
    }

    /// Complete the range and borrow the report. All storage is retained
    /// for [Self::reset]. Calling again without input does not add a tail.
    pub fn finalize(&mut self) -> Result<&SpectrumReport, SpectrumError> {
        self.end_range()?;
        let report = &mut self.report;
        if report.windows == 0 {
            return Err(SpectrumError::EmptyInput);
        }
        let mut strongest = 1e-20;
        report.peak = None;
        for (bin, p) in self.analysis.power.iter().enumerate() {
            let mean = p.sum / report.windows as f64;
            report.min[bin] = tenths(p.min);
            report.mean[bin] = tenths(mean);
            report.max[bin] = tenths(p.max);
            if mean > strongest {
                strongest = mean;
                report.peak = Some(SpectrumPeak {
                    bin,
                    hz: bin as f64 * f64::from(report.rate) / report.size as f64,
                    dbfs: 10.0 * mean.log10(),
                });
            }
        }
        Ok(report)
    }

    /// Finalize and transfer the owned report. Releases the FFT workspace.
    pub fn finish(mut self) -> Result<SpectrumReport, SpectrumError> {
        self.finalize()?;
        Ok(self.report)
    }

    /// Discard all ranges and partial windows, reusing the same storage.
    pub fn reset(&mut self) {
        self.filled = 0;
        self.range = Range::Empty;
        self.analysis.power.fill(Power::EMPTY);
        self.report.frames = 0;
        self.report.windows = 0;
        self.report.peak = None;
    }
}
