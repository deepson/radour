// SPDX-License-Identifier: GPL-3.0-or-later
//! Streaming, offline programme loudness and peak measurement for f32 PCM.
//! Feed one continuous range at its actual sample rate, in chronological
//! order. No automatic gain, resampling, mixing or clipping. The meter grows
//! two histories of window powers (at most 20 f64 values per second) and partitions
//! one on completion. Run it on a worker, outside the audio callback.
//! For a fixed range budget use [LoudnessMeter::with_frame_limit].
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
    /// Reservation failed or the configured per-range frame limit was exceeded.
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
    frame_limit: Option<u64>,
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
            frame_limit: None,
        })
    }

    /// Reserve the exact worst-case window counts for a range of up to
    /// `max_frames` sample frames. Pushes beyond this limit return
    /// [LoudnessError::HistoryFull] before changing any reading. The limit
    /// applies independently after each [Self::reset] or [Self::finish_and_reset].
    /// Existing buffers never shrink. For a strict memory budget set this
    /// once on a fresh meter. This remains an offline analyzer.
    pub fn with_frame_limit(mut self, max_frames: u64) -> Result<Self, LoudnessError> {
        if max_frames < self.frames {
            return Err(LoudnessError::HistoryFull);
        }
        self.windows.preallocate(max_frames)?;
        self.frame_limit = Some(max_frames);
        Ok(self)
    }

    /// Discard this range, including the pending interpolation tail. Keep
    /// channel roles, sample rate, frame limit and allocated buffers.
    pub fn reset(&mut self) {
        self.frames = 0;
        for channel in &mut self.channels {
            channel.peaks = Peaks::new();
            channel.filter.reset();
        }
        self.windows.reset();
    }

    /// Finalize the current range and start an independent one at frame
    /// zero. No IIR decay, FIR samples, partial windows, gates or maxima
    /// carry across the boundary. For a gap in one range use [Self::push_silence].
    pub fn finish_and_reset(&mut self) -> LoudnessReport {
        let report = self.report();
        self.reset();
        report
    }

    /// Accept whole frames, e.g. L R L R. A rejected block changes no reading.
    pub fn push_interleaved(&mut self, block: &[f32]) -> Result<(), LoudnessError> {
        let channels = self.channels.len();
        if !block.len().is_multiple_of(channels) {
            return Err(LoudnessError::BlockShape);
        }
        if block.iter().all(|&x| x == 0.0) {
            return self.push_silence((block.len() / channels) as u64);
        }
        self.push(block.len() / channels, |i, c| block[i * channels + c])
    }

    /// Accept one equal-length slice per channel. Empty slices are valid.
    pub fn push_planar(&mut self, block: &[&[f32]]) -> Result<(), LoudnessError> {
        if block.len() != self.channels.len() || block.iter().any(|b| b.len() != block[0].len()) {
            return Err(LoudnessError::BlockShape);
        }
        if block.iter().all(|plane| plane.iter().all(|&x| x == 0.0)) {
            return self.push_silence(block[0].len() as u64);
        }
        self.push(block[0].len(), |i, c| block[c][i])
    }

    fn push(
        &mut self,
        frames: usize,
        sample: impl Fn(usize, usize) -> f32,
    ) -> Result<(), LoudnessError> {
        let end = checked_end(self.frames, frames, self.channels.len(), &sample)?;
        self.reserve_history(end, false)?;
        self.process(frames, sample);
        self.frames = end;
        Ok(())
    }

    fn reserve_history(&mut self, end: u64, silent: bool) -> Result<(), LoudnessError> {
        if let Some(limit) = self.frame_limit {
            if end > limit {
                return Err(LoudnessError::HistoryFull);
            }
            return Ok(());
        }
        if end - self.frames < u64::from(self.windows.remaining()) {
            return Ok(());
        }
        let horizon = if silent {
            self.frames + self.silence_horizon(end - self.frames)
        } else {
            end
        };
        self.windows.reserve(self.frames, horizon)
    }

    // One arithmetic path for PCM and the active part of a gap. The caller
    // has validated the whole input and reserved any required history.
    fn process(&mut self, frames: usize, sample: impl Fn(usize, usize) -> f32) {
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
    }

    // Determine a safe reservation horizon before mutating any DSP state.
    // Probe only for long gaps with an active IIR and dynamic histories.
    // No fixed timeout or approximate decay threshold is assumed.
    fn silence_horizon(&self, frames: u64) -> u64 {
        let flush = self.windows.clear_frames();
        let mut tail = 0;
        for channel in &self.channels {
            let mut k = channel.filter;
            if k.at_rest() {
                continue;
            }
            if frames <= flush {
                return frames;
            }
            let mut elapsed = 0;
            for hop in self.windows.hop_lengths() {
                elapsed += u64::from(hop);
                if elapsed >= frames - flush {
                    return frames;
                }
                for _ in 0..hop {
                    k.apply(0.0);
                }
                k.flush();
                if k.at_rest() {
                    break;
                }
            }
            tail = tail.max(elapsed);
        }
        if tail == 0 && !self.windows.has_energy() {
            0
        } else {
            frames.min(tail + flush)
        }
    }

    /// Insert exactly `frames` digital-silence frames on every channel.
    /// Equivalent to contiguous zero PCM, including FIR peaks across the
    /// gap, K-weighting decay and all loudness windows. Do not use this to
    /// conceal missing input or to round out an incomplete final interval.
    pub fn push_silence(&mut self, frames: u64) -> Result<(), LoudnessError> {
        if frames == 0 {
            return Ok(());
        }
        let end = self
            .frames
            .checked_add(frames)
            .ok_or(LoudnessError::FrameOverflow)?;
        self.reserve_history(end, true)?;
        let mut left = frames;
        while left > 0 && self.channels.iter().any(|c| !c.filter.at_rest()) {
            let n = left.min(u64::from(self.windows.remaining()));
            self.process(n as usize, |_, _| 0.0);
            left -= n;
        }
        // LFE, for example, can still have pending FIR samples even when
        // all K-weighted channels are already at rest.
        for channel in &mut self.channels {
            channel.peaks.silence(left, &self.interpolator);
        }
        self.windows.silence(left);
        self.frames = end;
        Ok(())
    }

    /// Flush the interpolators, apply the two independent relative gates
    /// and return final readings. No zero-padding of the loudness windows.
    pub fn finish(mut self) -> LoudnessReport {
        self.report()
    }

    fn finish_with_powers(mut self) -> (LoudnessReport, Vec<f64>) {
        (self.report(), self.windows.momentary.powers)
    }

    // Destructive finalization: flush FIR tails and partition the short-term
    // powers in place. The caller must consume or reset this meter.
    fn report(&mut self) -> LoudnessReport {
        let channels = self.channels.len() as u16;
        let mut sample = 0.0_f64;
        let mut interpolated = 0.0_f64;
        for channel in &mut self.channels {
            let (a, b) = channel.peaks.finish(&self.interpolator);
            sample = sample.max(a);
            interpolated = interpolated.max(b);
        }
        let db = |v: f64| (v > 0.0).then(|| 20.0 * v.log10());
        let m = &self.windows.momentary;
        let s = &mut self.windows.short_term;
        LoudnessReport {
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
        }
    }
}
