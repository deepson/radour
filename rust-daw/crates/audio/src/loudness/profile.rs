// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline 100 ms loudness and sample peak profile in bounded memory.
//!
//! The sink receives complete points as they become available. Call
//! [LoudnessProfile::finish] once for the final partial interval and totals.
//! This path stores neither the PCM nor a list of readings. It does not
//! interpolate peaks or apply the integrated / range gates.

use super::gates::{MOMENTARY, Rolling, SHORT_TERM, loudness};
use super::{ChannelRole, KWeight, LoudnessError, checked_end, default_roles, validate_layout};

/// One non-overlapping interval [start, end) in absolute audio frames.
/// Loudness windows look back from end over 400 ms and 3 s respectively.
/// None denotes an incomplete window or no contributing signal. Peak fields
/// and full_scale_samples describe this interval alone, including any LFE.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfilePoint {
    pub start: u64,
    pub end: u64,
    pub partial: bool,
    pub momentary_lufs: Option<f64>,
    pub short_term_lufs: Option<f64>,
    pub sample_peak_dbfs: Option<f64>,
    /// First frame containing the largest absolute nonzero sample.
    pub peak_frame: Option<u64>,
    /// Zero-based input channel. Ties within a frame use the first channel.
    pub peak_channel: Option<u16>,
    /// Individual samples at or above full scale in either polarity.
    pub full_scale_samples: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Position {
    frame: u64,
    channel: u16,
}

/// Peak and sample counts over the entire input, including a partial tail.
/// An empty stream has zero points and identical start and end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileSummary {
    pub start: u64,
    pub end: u64,
    pub points: u64,
    pub sample_peak_dbfs: Option<f64>,
    pub peak_frame: Option<u64>,
    pub peak_channel: Option<u16>,
    pub full_scale_samples: u64,
}

#[derive(Default)]
struct Peak {
    magnitude: f32,
    position: Option<Position>,
    count: u64,
}

impl Peak {
    fn observe(&mut self, x: f32, frame: u64, channel: u16) {
        let magnitude = x.abs();
        self.count += u64::from(magnitude >= 1.0);
        if magnitude > self.magnitude {
            self.magnitude = magnitude;
            self.position = Some(Position { frame, channel });
        }
    }

    fn db(&self) -> Option<f64> {
        self.position
            .map(|_| 20.0 * f64::from(self.magnitude).log10())
    }

    fn merge(&mut self, interval: &Self) {
        self.count += interval.count;
        if interval.magnitude > self.magnitude {
            self.magnitude = interval.magnitude;
            self.position = interval.position;
        }
    }
}

struct Channel {
    weight: f64,
    filter: KWeight,
}

/// A 100 ms grid anchored at the supplied start position. Supply each
/// contiguous frame exactly once, in chronological order. Represent missing
/// material within the range as zeros, never by skipping a time interval.
pub struct LoudnessProfile {
    origin: u64,
    start: u64,
    end: u64,
    points: u64,
    channels: Vec<Channel>,
    rolling: Rolling,
    has_signal: bool,
    silent_hops: usize,
    interval: Peak,
    total: Peak,
}

impl LoudnessProfile {
    /// Mono or stereo, 8000–384000 Hz, absolute start in sample frames.
    pub fn new(rate: u32, channels: u16, start: u64) -> Result<Self, LoudnessError> {
        Self::with_roles(rate, default_roles(channels)?, start)
    }

    /// The order of roles matches input order, including LFE channels.
    pub fn with_roles(rate: u32, roles: &[ChannelRole], start: u64) -> Result<Self, LoudnessError> {
        validate_layout(rate, roles)?;
        let filter = KWeight::new(rate);
        Ok(Self {
            origin: start,
            start,
            end: start,
            points: 0,
            channels: roles
                .iter()
                .map(|role| Channel {
                    weight: role.weight(),
                    filter,
                })
                .collect(),
            rolling: Rolling::new(rate),
            has_signal: false,
            silent_hops: SHORT_TERM,
            interval: Peak::default(),
            total: Peak::default(),
        })
    }

    /// Accept complete interleaved frames. A rejected block emits nothing
    /// and preserves all pending measurements and absolute positions.
    pub fn push_interleaved(
        &mut self,
        block: &[f32],
        emit: impl FnMut(ProfilePoint),
    ) -> Result<(), LoudnessError> {
        let channels = self.channels.len();
        if !block.len().is_multiple_of(channels) {
            return Err(LoudnessError::BlockShape);
        }
        self.push(block.len() / channels, |i, c| block[i * channels + c], emit)
    }

    /// Accept one equal-length slice per channel. Empty slices are valid.
    pub fn push_planar(
        &mut self,
        block: &[&[f32]],
        emit: impl FnMut(ProfilePoint),
    ) -> Result<(), LoudnessError> {
        if block.len() != self.channels.len() || block.iter().any(|b| b.len() != block[0].len()) {
            return Err(LoudnessError::BlockShape);
        }
        self.push(block[0].len(), |i, c| block[c][i], emit)
    }

    fn push(
        &mut self,
        frames: usize,
        sample: impl Fn(usize, usize) -> f32,
        mut emit: impl FnMut(ProfilePoint),
    ) -> Result<(), LoudnessError> {
        let end = checked_end(self.end, frames, self.channels.len(), &sample)?;
        // Bound the worst-case count of samples >= 0 dBFS, regardless of
        // signal level. The absolute origin is not part of this count.
        if (end - self.origin)
            .checked_mul(self.channels.len() as u64)
            .is_none()
        {
            return Err(LoudnessError::FrameOverflow);
        }
        for i in 0..frames {
            let mut power = 0.0;
            for (c, channel) in self.channels.iter_mut().enumerate() {
                let x = sample(i, c);
                self.interval.observe(x, self.end, c as u16);
                if channel.weight != 0.0 {
                    self.has_signal |= x != 0.0;
                    let y = channel.filter.apply(f64::from(x));
                    power += channel.weight * y * y;
                }
            }
            self.end += 1;
            if self.rolling.push(power) {
                for channel in &mut self.channels {
                    channel.filter.flush();
                }
                // Suppress residual IIR decay in windows composed entirely
                // of digital silence. Keep real signals quieter than -70 LUFS.
                self.silent_hops = if self.has_signal {
                    0
                } else {
                    (self.silent_hops + 1).min(SHORT_TERM)
                };
                self.has_signal = false;
                emit(self.point(false));
            }
        }
        Ok(())
    }

    fn point(&mut self, partial: bool) -> ProfilePoint {
        let level = |width| {
            if partial || self.silent_hops >= width {
                None
            } else {
                loudness(self.rolling.power(width))
            }
        };
        let peak = std::mem::take(&mut self.interval);
        self.total.merge(&peak);
        self.points += 1;
        ProfilePoint {
            start: std::mem::replace(&mut self.start, self.end),
            end: self.end,
            partial,
            momentary_lufs: level(MOMENTARY),
            short_term_lufs: level(SHORT_TERM),
            sample_peak_dbfs: peak.db(),
            peak_frame: peak.position.map(|p| p.frame),
            peak_channel: peak.position.map(|p| p.channel),
            full_scale_samples: peak.count,
        }
    }

    /// Emit at most one partial interval with peaks and no M/S readings.
    /// No silence is appended to complete the last window.
    pub fn finish(mut self, mut emit: impl FnMut(ProfilePoint)) -> ProfileSummary {
        if self.end != self.start {
            emit(self.point(true));
        }
        ProfileSummary {
            start: self.origin,
            end: self.end,
            points: self.points,
            sample_peak_dbfs: self.total.db(),
            peak_frame: self.total.position.map(|p| p.frame),
            peak_channel: self.total.position.map(|p| p.channel),
            full_scale_samples: self.total.count,
        }
    }
}
