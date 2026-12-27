// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-03. Spectrum analysis of a copy of the input PCM. Prepare a
//! [SelectionFft] for each selection or a separate [Rta] per signal tap.
//! The hot paths reuse their buffers. Run transforms on an analysis worker,
//! outside the audio callback. No planner, I/O, locks or changes to audio.
//!
//! See doc/lab/lanes/spectrum-03.md for scales and differential tests.

mod fft;
mod rta;
mod selection;

pub use rta::{RTA_STEP, Rta, RtaFrame, RtaSpeed, RtaWarp};
pub use selection::{SELECTION_BINS, SELECTION_SIZE, SelectionFft, SpectrumPeak, SpectrumReport};

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpectrumError {
    InvalidRate,
    InvalidChannelCount,
    InvalidChannel,
    BlockShape,
    NonFiniteSample { frame: u64, channel: u16 },
    FrameOverflow,
    EmptyInput,
    MixedInput,
    WindowOrder,
    RangeLength,
}

impl fmt::Display for SpectrumError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRate => f.write_str("spectrum requires 8000–384000 Hz"),
            Self::InvalidChannelCount => f.write_str("invalid channel count for this analyzer"),
            Self::InvalidChannel => f.write_str("spectrum channel is out of range"),
            Self::BlockShape => f.write_str("invalid spectrum input block shape"),
            Self::NonFiniteSample {frame, channel} => write!(f, "non-finite sample at frame {frame}, channel {channel}"),
            Self::FrameOverflow => f.write_str("spectrum frame or window count overflow"),
            Self::EmptyInput => f.write_str("spectrum requires at least one audio frame"),
            Self::MixedInput => f.write_str("cannot mix direct FFT windows and PCM blocks within one range"),
            Self::WindowOrder => f.write_str("submit all windows of each channel in channel order, ending with at most one short window"),
            Self::RangeLength => f.write_str("incomplete or unequal channel coverage in spectrum range"),
        }
    }
}

impl std::error::Error for SpectrumError {}

#[derive(Clone, Copy)]
struct Layout {
    channels: usize,
    first: usize,
    count: usize,
}

impl Layout {
    fn new(rate: u32, channels: u16, selected: Option<u16>) -> Result<Self, SpectrumError> {
        if !(8000..=384000).contains(&rate) {
            return Err(SpectrumError::InvalidRate);
        }
        if !(1..=32).contains(&channels) {
            return Err(SpectrumError::InvalidChannelCount);
        }
        if selected.is_some_and(|c| c >= channels) {
            return Err(SpectrumError::InvalidChannel);
        }
        Ok(Self {
            channels: usize::from(channels),
            first: usize::from(selected.unwrap_or(0)),
            count: if selected.is_some() {
                1
            } else {
                usize::from(channels)
            },
        })
    }
}

#[derive(Clone, Copy)]
enum Block<'a> {
    Interleaved(&'a [f32]),
    Planar(&'a [&'a [f32]]),
}

impl Block<'_> {
    // Preflight complete PCM blocks before modifying either analyzer.
    // In single-channel mode only the selected source contributes.
    fn validate(self, layout: Layout, start: u64) -> Result<usize, SpectrumError> {
        let n = match self {
            Self::Interleaved(block) if block.len().is_multiple_of(layout.channels) => {
                block.len() / layout.channels
            }
            Self::Planar(block)
                if block.len() == layout.channels
                    && block.iter().all(|b| b.len() == block[0].len()) =>
            {
                block[0].len()
            }
            _ => return Err(SpectrumError::BlockShape),
        };
        start
            .checked_add(n as u64)
            .and_then(|frames| frames.checked_mul(layout.count as u64))
            .ok_or(SpectrumError::FrameOverflow)?;
        for c in layout.first..layout.first + layout.count {
            let bad = match self {
                Self::Interleaved(block) => block
                    .chunks_exact(layout.channels)
                    .position(|frame| !frame[c].is_finite()),
                Self::Planar(block) => block[c].iter().position(|x| !x.is_finite()),
            };
            if let Some(i) = bad {
                return Err(SpectrumError::NonFiniteSample {
                    frame: start + i as u64,
                    channel: c as u16,
                });
            }
        }
        Ok(n)
    }

    fn copy(self, layout: Layout, channel: usize, offset: usize, output: &mut [f32]) {
        let c = channel + layout.first;
        let end = offset + output.len();
        match self {
            Self::Planar(data) => output.copy_from_slice(&data[c][offset..end]),
            Self::Interleaved(data) if layout.channels == 1 => {
                output.copy_from_slice(&data[offset..end])
            }
            Self::Interleaved(data) => {
                let input = &data[offset * layout.channels..end * layout.channels];
                for (value, frame) in output.iter_mut().zip(input.chunks_exact(layout.channels)) {
                    *value = frame[c];
                }
            }
        }
    }
}
