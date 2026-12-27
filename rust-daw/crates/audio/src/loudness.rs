// SPDX-License-Identifier: GPL-3.0-or-later
//! Streaming, offline programme loudness and peak measurement for f32 PCM.
//! Feed one continuous range at its actual sample rate, in chronological
//! order. No automatic gain, resampling, mixing or clipping. The meter grows
//! two histories of window powers (at most 20 f64 values per second) and sorts
//! one on completion. Run it on a worker, outside the audio callback.
//! For a fixed-memory time series use [profile::LoudnessProfile].
//! For a two-pass, gain-only Float32 render use [normalize::plan].
//!
//! See doc/lab/lanes/loudness-03.md for equations and differential tests.

pub mod compare;
pub mod edges;
mod filter;
mod gates;
pub mod normalize;
pub mod profile;

use filter::{Interpolator, KWeight, Peaks};
use gates::Windows;
use std::fmt;

/// Power weights for conventional channel layouts. The order of the roles
/// must exactly match the input. All channels participate in both peaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelRole {
    /// Mono, left, right or centre, weight 1.
    Front,
    /// Left or right surround, weight 1.41.
    Surround,
    /// Low-frequency effects, excluded from all loudness statistics.
    Lfe,
}

impl ChannelRole {
    fn weight(self) -> f64 {
        match self {
            Self::Front => 1.0,
            Self::Surround => 1.41,
            Self::Lfe => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoudnessError {
    InvalidRate,
    InvalidChannelCount,
    RolesRequired,
    BlockShape,
    /// Absolute frame and channel within this meter, both zero-based.
    NonFiniteSample {
        frame: u64,
        channel: u16,
    },
    FrameOverflow,
    HistoryFull,
}

impl fmt::Display for LoudnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRate => f.write_str("loudness requires a sample rate of 8000–384000 Hz"),
            Self::InvalidChannelCount => f.write_str("loudness requires 1–64 channels"),
            Self::RolesRequired => {
                f.write_str("multichannel loudness requires explicit channel roles")
            }
            Self::BlockShape => f.write_str("incomplete frame or mismatched channel buffers"),
            Self::NonFiniteSample { frame, channel } => {
                write!(f, "non-finite sample at frame {frame}, channel {channel}")
            }
            Self::FrameOverflow => f.write_str("loudness frame count overflow"),
            Self::HistoryFull => f.write_str("cannot reserve loudness history"),
        }
    }
}

impl std::error::Error for LoudnessError {}

fn default_roles(channels: u16) -> Result<&'static [ChannelRole], LoudnessError> {
    match channels {
        1 => Ok(&[ChannelRole::Front]),
        2 => Ok(&[ChannelRole::Front; 2]),
        3..=64 => Err(LoudnessError::RolesRequired),
        _ => Err(LoudnessError::InvalidChannelCount),
    }
}

fn validate_layout(rate: u32, roles: &[ChannelRole]) -> Result<(), LoudnessError> {
    if !(8000..=384000).contains(&rate) {
        return Err(LoudnessError::InvalidRate);
    }
    if !(1..=64).contains(&roles.len()) {
        return Err(LoudnessError::InvalidChannelCount);
    }
    Ok(())
}

// Validate the full block before updating filter state or emitting a point.
fn checked_end(
    start: u64,
    frames: usize,
    channels: usize,
    sample: &impl Fn(usize, usize) -> f32,
) -> Result<u64, LoudnessError> {
    let end = start
        .checked_add(frames as u64)
        .ok_or(LoudnessError::FrameOverflow)?;
    for i in 0..frames {
        for c in 0..channels {
            if !sample(i, c).is_finite() {
                return Err(LoudnessError::NonFiniteSample {
                    frame: start + i as u64,
                    channel: c as u16,
                });
            }
        }
    }
    Ok(end)
}

/// All readings cover the supplied range. None means unavailable (no full
/// window, no power, or no blocks passing the gate). Zero dB is a real peak.
/// Momentary and short-term readings use complete windows ending on the last
/// 100 ms boundary. A partial final interval contributes to the peaks only.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct LoudnessReport {
    pub frames: u64,
    pub rate: u32,
    pub channels: u16,
    /// Integrated loudness, gated at −70 LUFS and −10 LU relative.
    pub integrated_lufs: Option<f64>,
    /// Latest 400 ms and 3 s windows, ungated.
    pub momentary_lufs: Option<f64>,
    pub short_term_lufs: Option<f64>,
    pub max_momentary_lufs: Option<f64>,
    pub max_short_term_lufs: Option<f64>,
    /// Difference between the 95th and 10th percentiles of 3 s windows,
    /// gated at −70 LUFS and −20 LU relative. A single survivor gives zero.
    pub range_lu: Option<f64>,
    pub sample_peak_dbfs: Option<f64>,
    /// Maximum absolute level across original and 4x interpolated samples.
    pub true_peak_dbtp: Option<f64>,
}

struct Channel {
    weight: f64,
    filter: KWeight,
    peaks: Peaks,
}

pub struct LoudnessMeter {
    rate: u32,
    frames: u64,
    channels: Vec<Channel>,
    interpolator: Interpolator,
    windows: Windows,
}

impl LoudnessMeter {
    /// Mono is measured once. Stereo sums two channel powers independently.
    /// For more than two channels use [Self::with_roles].
    pub fn new(rate: u32, channels: u16) -> Result<Self, LoudnessError> {
        Self::with_roles(rate, default_roles(channels)?)
    }

    /// Use one role per channel, 1–64 channels and 8000–384000 Hz.
    pub fn with_roles(rate: u32, roles: &[ChannelRole]) -> Result<Self, LoudnessError> {
        validate_layout(rate, roles)?;
        let filter = KWeight::new(rate);
        let channels = roles
            .iter()
            .map(|role| Channel {
                weight: role.weight(),
                filter,
                peaks: Peaks::new(),
            })
            .collect();
        Ok(Self {
            rate,
            frames: 0,
            channels,
            interpolator: Interpolator::new(),
            windows: Windows::new(rate),
        })
    }

    /// Accept whole frames, e.g. L R L R. A rejected block changes no reading.
    pub fn push_interleaved(&mut self, block: &[f32]) -> Result<(), LoudnessError> {
        let channels = self.channels.len();
        if !block.len().is_multiple_of(channels) {
            return Err(LoudnessError::BlockShape);
        }
        self.push(block.len() / channels, |i, c| block[i * channels + c])
    }

    /// Accept one equal-length slice per channel. Empty slices are valid.
    pub fn push_planar(&mut self, block: &[&[f32]]) -> Result<(), LoudnessError> {
        if block.len() != self.channels.len() || block.iter().any(|b| b.len() != block[0].len()) {
            return Err(LoudnessError::BlockShape);
        }
        self.push(block[0].len(), |i, c| block[c][i])
    }

    fn push(
        &mut self,
        frames: usize,
        sample: impl Fn(usize, usize) -> f32,
    ) -> Result<(), LoudnessError> {
        if frames == 0 {
            return Ok(());
        }
        let end = checked_end(self.frames, frames, self.channels.len(), &sample)?;
        self.windows.reserve(frames)?;
        for i in 0..frames {
            let mut power = 0.0;
            for (c, channel) in self.channels.iter_mut().enumerate() {
                let x = f64::from(sample(i, c));
                channel.peaks.push(x, &self.interpolator);
                if channel.weight != 0.0 {
                    let y = channel.filter.apply(x);
                    power += channel.weight * y * y;
                }
            }
            if self.windows.push(power) {
                for channel in &mut self.channels {
                    channel.filter.flush();
                }
            }
        }
        self.frames = end;
        Ok(())
    }

    /// Flush the interpolators, apply the two independent relative gates
    /// and return final readings. No zero-padding of the loudness windows.
    pub fn finish(self) -> LoudnessReport {
        self.finish_with_powers().0
    }

    fn finish_with_powers(self) -> (LoudnessReport, Vec<f64>) {
        let channels = self.channels.len() as u16;
        let mut sample = 0.0_f64;
        let mut interpolated = 0.0_f64;
        for channel in self.channels {
            let (a, b) = channel.peaks.finish(&self.interpolator);
            sample = sample.max(a);
            interpolated = interpolated.max(b);
        }
        let db = |v: f64| (v > 0.0).then(|| 20.0 * v.log10());
        let m = self.windows.momentary;
        let s = self.windows.short_term;
        let report = LoudnessReport {
            frames: self.frames,
            rate: self.rate,
            channels,
            momentary_lufs: m.last(),
            short_term_lufs: s.last(),
            max_momentary_lufs: m.max(),
            max_short_term_lufs: s.max(),
            integrated_lufs: m.integrated(),
            range_lu: s.range(),
            sample_peak_dbfs: db(sample),
            true_peak_dbtp: db(interpolated),
        };
        (report, m.powers)
    }
}
