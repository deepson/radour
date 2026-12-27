// SPDX-License-Identifier: GPL-3.0-or-later
//! EXP-07. Inspect PCM edges without editing the recording. Every position
//! is a zero-based frame relative to the supplied range. Ends are exclusive.
//! The plan always retains a single continuous source interval, including
//! all internal pauses, followed by any requested digital padding.
//!
//! The default threshold and strict comparison match Ardour export. The
//! optional voice preset is a heuristic and can miss quiet material.
//! See doc/lab/lanes/edges-03.md for comparison cases and limits.

use super::{LoudnessError, checked_end};
use serde::Serialize;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct EdgeSettings {
    /// A frame is active if any channel's magnitude strictly exceeds this
    /// threshold. Use -320 for exact digital silence, as in SilenceTester.
    pub threshold_dbfs: f32,
    /// Number of active frames required within one group, at least one.
    pub min_active: u64,
    /// Maximum consecutive inactive frames allowed between two active
    /// frames in the same group. Gaps do not count toward min_active.
    pub hold: u64,
    /// Retain up to this many source frames before the first confirmed group.
    pub pre_roll: u64,
    /// Retain up to this many source frames after the final confirmed group.
    pub tail: u64,
    /// Additional zero frames before and after the retained source interval.
    pub pad_before: u64,
    pub pad_after: u64,
}

impl Default for EdgeSettings {
    fn default() -> Self {
        Self {
            threshold_dbfs: -90.0,
            min_active: 1,
            hold: 0,
            pre_roll: 0,
            tail: 0,
            pad_before: 0,
            pad_after: 0,
        }
    }
}

impl EdgeSettings {
    /// Suggested settings for spoken takes. This is a gate, not a speech
    /// classifier. Inspect low-level starts and decays before trimming.
    /// Round each interval up to the nearest whole input frame.
    pub fn voice(rate: u32) -> Self {
        let ms = |n: u64| (u64::from(rate) * n).div_ceil(1000);
        Self {
            threshold_dbfs: -60.0,
            min_active: ms(1),
            hold: ms(3),
            pre_roll: ms(20),
            tail: ms(250),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeStatus {
    Empty,
    /// All samples at or below threshold, possibly including quiet sound.
    Silence,
    /// Activity was observed, but no group reached the requested minimum.
    Unconfirmed,
    Signal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EdgePlan {
    /// Read [source_start, source_end) intact in a second pass.
    pub source_start: u64,
    pub source_end: u64,
    pub kept_frames: u64,
    pub pre_roll_kept: u64,
    pub tail_kept: u64,
    /// Additional source frames required to cover the full requested tail.
    /// Appended silence cannot recover an omitted decay.
    pub tail_missing: u64,
    /// pad_before + kept_frames + pad_after.
    pub output_frames: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct EdgeReport {
    pub rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub settings: EdgeSettings,
    pub status: EdgeStatus,
    /// Raw threshold-only counts. For a fully quiet stream each equals
    /// frames. They overlap in that case and must not be added together.
    pub leading_silence: u64,
    pub trailing_silence: u64,
    /// Each active frame counts once, irrespective of how many channels
    /// were above threshold.
    pub above_threshold_frames: u64,
    /// Activity in groups below min_active, including any such groups
    /// inside the continuous retained interval.
    pub ignored_active_frames: u64,
    /// Confirmed interval before pre-roll and tail, or None without signal.
    pub signal_start: Option<u64>,
    pub signal_end: Option<u64>,
    /// None for empty, quiet or unconfirmed material. Never advise cutting
    /// an entire unconfirmed recording down to only synthetic silence.
    pub plan: Option<EdgePlan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeError {
    Input(LoudnessError),
    InvalidThreshold,
    InvalidMinimum,
    OutputOverflow,
}

impl fmt::Display for EdgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(error) => error.fmt(f),
            Self::InvalidThreshold => {
                f.write_str("edge threshold must be finite and in [-320, 0) dBFS")
            }
            Self::InvalidMinimum => {
                f.write_str("edge detection requires at least one active frame")
            }
            Self::OutputOverflow => f.write_str("padded frame count exceeds u64"),
        }
    }
}

impl std::error::Error for EdgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(error) => Some(error),
            _ => None,
        }
    }
}

impl From<LoudnessError> for EdgeError {
    fn from(error: LoudnessError) -> Self {
        Self::Input(error)
    }
}

/// A constant-memory detector. Supply one continuous render, including its
/// available FX tail. The analyzer never fills missing source data for you.
pub struct EdgeAnalyzer {
    report: EdgeReport,
    threshold: f32,
    group_start: u64,
    group_active: u64,
    last_active_end: u64,
}

impl EdgeAnalyzer {
    /// 8000–384000 Hz, 1–64 channels. All channels participate equally,
    /// including LFE. These measurements do not use loudness weights.
    pub fn new(rate: u32, channels: u16, settings: EdgeSettings) -> Result<Self, EdgeError> {
        if !(8000..=384000).contains(&rate) {
            return Err(LoudnessError::InvalidRate.into());
        }
        if !(1..=64).contains(&channels) {
            return Err(LoudnessError::InvalidChannelCount.into());
        }
        if !(-320.0..0.0).contains(&settings.threshold_dbfs) {
            return Err(EdgeError::InvalidThreshold);
        }
        if settings.min_active == 0 {
            return Err(EdgeError::InvalidMinimum);
        }
        settings
            .pad_before
            .checked_add(settings.pad_after)
            .ok_or(EdgeError::OutputOverflow)?;
        // AudioGrapher::SilenceTester<float> treats thresholds at or
        // below -318.8 dB as a request to test for digital zeros only.
        let threshold = if settings.threshold_dbfs > -318.8 {
            10.0_f32.powf(settings.threshold_dbfs * 0.05)
        } else {
            0.0
        };
        Ok(Self {
            report: EdgeReport {
                rate,
                channels,
                frames: 0,
                settings,
                status: EdgeStatus::Empty,
                leading_silence: 0,
                trailing_silence: 0,
                above_threshold_frames: 0,
                ignored_active_frames: 0,
                signal_start: None,
                signal_end: None,
                plan: None,
            },
            threshold,
            group_start: 0,
            group_active: 0,
            last_active_end: 0,
        })
    }

    /// Only complete interleaved frames. Invalid input leaves state intact.
    pub fn push_interleaved(&mut self, data: &[f32]) -> Result<(), EdgeError> {
        let channels = usize::from(self.report.channels);
        if !data.len().is_multiple_of(channels) {
            return Err(LoudnessError::BlockShape.into());
        }
        self.push(data.len() / channels, |i, c| data[i * channels + c])
    }

    /// One equal-length slice per channel.
    pub fn push_planar(&mut self, data: &[&[f32]]) -> Result<(), EdgeError> {
        if data.len() != usize::from(self.report.channels)
            || data.iter().any(|plane| plane.len() != data[0].len())
        {
            return Err(LoudnessError::BlockShape.into());
        }
        self.push(data[0].len(), |i, c| data[c][i])
    }

    /// Represent a known gap of zero-valued PCM, without allocating a block.
    pub fn push_silence(&mut self, frames: u64) -> Result<(), EdgeError> {
        self.report.frames = self
            .report
            .frames
            .checked_add(frames)
            .ok_or(LoudnessError::FrameOverflow)?;
        Ok(())
    }

    fn push(
        &mut self,
        frames: usize,
        sample: impl Fn(usize, usize) -> f32,
    ) -> Result<(), EdgeError> {
        let start = self.report.frames;
        let channels = usize::from(self.report.channels);
        let end = checked_end(start, frames, channels, &sample)?;
        for i in 0..frames {
            if (0..channels).any(|c| sample(i, c).abs() > self.threshold) {
                self.active(start + i as u64);
            }
        }
        self.report.frames = end;
        Ok(())
    }

    fn active(&mut self, i: u64) {
        if self.report.above_threshold_frames == 0 {
            self.report.leading_silence = i;
        }
        if i - self.last_active_end > self.report.settings.hold {
            self.close_group();
        }
        if self.group_active == 0 {
            self.group_start = i;
        }
        // Each counter is bounded by the validated exclusive end. Neither
        // the size of the gaps nor the number of channels enters the count.
        self.report.above_threshold_frames += 1;
        self.group_active += 1;
        self.last_active_end = i + 1;
    }

    fn close_group(&mut self) {
        if self.group_active >= self.report.settings.min_active {
            self.report.signal_start.get_or_insert(self.group_start);
            self.report.signal_end = Some(self.last_active_end);
        } else {
            self.report.ignored_active_frames += self.group_active;
        }
        self.group_active = 0;
    }

    /// Close the last group, including an unpadded partial block. Preserve
    /// all source frames between confirmed groups, however long the pause.
    pub fn finish(mut self) -> Result<EdgeReport, EdgeError> {
        self.close_group();
        let mut r = self.report;
        let s = r.settings;
        r.trailing_silence = r.frames - self.last_active_end;
        if let (Some(start), Some(end)) = (r.signal_start, r.signal_end) {
            r.status = EdgeStatus::Signal;
            let pre_roll_kept = s.pre_roll.min(start);
            let tail_kept = s.tail.min(r.frames - end);
            let source_start = start - pre_roll_kept;
            let source_end = end + tail_kept;
            let kept_frames = source_end - source_start;
            let output_frames = kept_frames
                .checked_add(s.pad_before)
                .and_then(|n| n.checked_add(s.pad_after))
                .ok_or(EdgeError::OutputOverflow)?;
            r.plan = Some(EdgePlan {
                source_start,
                source_end,
                kept_frames,
                pre_roll_kept,
                tail_kept,
                tail_missing: s.tail - tail_kept,
                output_frames,
            });
        } else if r.above_threshold_frames != 0 {
            r.status = EdgeStatus::Unconfirmed;
        } else if r.frames != 0 {
            r.status = EdgeStatus::Silence;
            r.leading_silence = r.frames;
        }
        Ok(r)
    }
}
