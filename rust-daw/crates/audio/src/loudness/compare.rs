// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan gain-only audition of two renders of the same line. A is the original,
//! B the alternative. Use the same channel roles, playback chain and interval
//! definitions for both. The caller retains the full, unmodified source PCM.
//! Re-measure both attenuated streams and call [ComparisonPlan::verify]:
//! absolute gating can change the set of windows contributing to LUFS-I.

use super::LoudnessReport;
use serde::Serialize;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Take {
    A,
    B,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", content = "take", rename_all = "snake_case")]
pub enum ComparisonError {
    InvalidFrameRate,
    InvalidCeiling,
    InvalidReport(Take),
    IncompleteReport(Take),
    TooShort(Take),
    TooQuiet(Take),
    DifferentRates,
    DifferentChannelCounts,
    DurationOverflow,
    TargetBelowGate,
    RenderFormatChanged(Take),
    RenderLengthChanged(Take),
}

impl fmt::Display for ComparisonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFrameRate => f.write_str("video frame rate must be a positive ratio"),
            Self::InvalidCeiling => f.write_str("invalid true peak ceiling"),
            Self::InvalidReport(t) => write!(f, "take {t:?} has inconsistent measurements"),
            Self::IncompleteReport(t) => write!(f, "take {t:?} has incomplete measurements"),
            Self::TooShort(t) => write!(f, "take {t:?} has no full 400 ms window"),
            Self::TooQuiet(t) => write!(f, "take {t:?} has no loudness above the absolute gate"),
            Self::DifferentRates => f.write_str("takes have different sample rates"),
            Self::DifferentChannelCounts => f.write_str("takes have different channel counts"),
            Self::DurationOverflow => f.write_str("duration difference is out of range"),
            Self::TargetBelowGate => {
                f.write_str("true peak ceiling puts the target at or below -70 LUFS")
            }
            Self::RenderFormatChanged(t) => write!(f, "take {t:?} changed rate or channel count"),
            Self::RenderLengthChanged(t) => write!(f, "take {t:?} changed length"),
        }
    }
}

impl std::error::Error for ComparisonError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DurationChange {
    Equal,
    Longer,
    Shorter,
}

/// One measured programme length and LUFS-I, with no inferred peak or
/// short-term data. Use the same channel layout and meter for both inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasuredLevel {
    pub frames: u64,
    pub integrated_lufs: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct LevelTrim {
    pub frames: u64,
    pub integrated_lufs: f64,
    pub gain_db: f64,
}

/// Relative comparison without a peak constraint. Deltas are B minus A.
/// The video difference is absent when there is no exact editing frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct LevelMatch {
    pub rate: u32,
    pub fps: Option<[u32; 2]>,
    pub a: LevelTrim,
    pub b: LevelTrim,
    pub target_lufs: f64,
    pub delta_lu: f64,
    pub change: DurationChange,
    pub delta_samples: i64,
    pub delta_ms: f64,
    pub delta_video_frames: Option<i64>,
}

/// Match two integrated readings by attenuation only. For a true peak
/// ceiling and post-render verification use [plan] with full reports.
pub fn match_levels(
    rate: u32,
    a: MeasuredLevel,
    b: MeasuredLevel,
    fps: Option<[u32; 2]>,
) -> Result<LevelMatch, ComparisonError> {
    use ComparisonError::*;
    if fps.is_some_and(|[n, d]| n == 0 || d == 0) {
        return Err(InvalidFrameRate);
    }
    for (take, level) in [(Take::A, a), (Take::B, b)] {
        if !(8000..=384000).contains(&rate) || !level.integrated_lufs.is_finite() {
            return Err(InvalidReport(take));
        }
        if level.frames < u64::from((4 * rate + 5) / 10) {
            return Err(TooShort(take));
        }
        if level.integrated_lufs < -70.0 {
            return Err(TooQuiet(take));
        }
    }
    // Subtract before converting. Even durations above 2^53 can differ by
    // one sample. The largest numerator here uses 64 + 32 bits.
    let delta = i128::from(b.frames) - i128::from(a.frames);
    let delta_samples = i64::try_from(delta).map_err(|_| DurationOverflow)?;
    let delta_video_frames = if let Some([num, den]) = fps {
        let denominator = i128::from(rate) * i128::from(den);
        let rounded = (delta.abs() * i128::from(num) + denominator / 2) / denominator;
        Some(i64::try_from(delta.signum() * rounded).map_err(|_| DurationOverflow)?)
    } else {
        None
    };
    let target_lufs = a.integrated_lufs.min(b.integrated_lufs);
    let trim = |input: MeasuredLevel| LevelTrim {
        frames: input.frames,
        integrated_lufs: input.integrated_lufs,
        gain_db: target_lufs - input.integrated_lufs,
    };
    Ok(LevelMatch {
        rate,
        fps,
        a: trim(a),
        b: trim(b),
        target_lufs,
        delta_lu: b.integrated_lufs - a.integrated_lufs,
        change: match delta_samples {
            0 => DurationChange::Equal,
            1.. => DurationChange::Longer,
            _ => DurationChange::Shorter,
        },
        delta_samples,
        delta_ms: delta_samples as f64 * 1000.0 / f64::from(rate),
        delta_video_frames,
    })
}

/// Original measurements and total trim. Multiply every channel by
/// gain_linear once, in f64, then round the product to f32 for playback.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TakePlan {
    pub frames: u64,
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub gain_db: f64,
    pub gain_linear: f64,
}

/// All differences are B minus A. No resampling, time stretch, trimming
/// of duration or padding. The gains already include common_gain_db.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ComparisonPlan {
    pub rate: u32,
    pub channels: u16,
    /// Video frames per second as [numerator, denominator].
    pub fps: [u32; 2],
    pub a: TakePlan,
    pub b: TakePlan,
    pub change: DurationChange,
    /// Exact difference in sample frames per channel.
    pub delta_samples: i64,
    pub delta_ms: f64,
    /// Nearest video frame, half-way cases away from zero.
    pub delta_video_frames: i64,
    /// Predicted level; final LUFS-I needs a fresh measurement.
    pub target_lufs: f64,
    pub common_gain_db: f64,
    pub ceiling_dbtp: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct VerifiedTake {
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    /// Measured minus target, including effects of changed loudness gates.
    pub target_error_lu: f64,
    /// Negative when the measured peak exceeds the requested ceiling.
    pub headroom_db: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verification {
    pub a: VerifiedTake,
    pub b: VerifiedTake,
    /// Measured B minus measured A. Never used to apply another gain.
    pub residual_lu: f64,
    /// None when no peak limit was requested.
    pub ceiling_met: Option<bool>,
}

fn read(take: Take, report: &LoudnessReport) -> Result<TakePlan, ComparisonError> {
    use ComparisonError::*;
    let invalid = InvalidReport(take);
    let incomplete = IncompleteReport(take);
    if !(8000..=384000).contains(&report.rate) || !(1..=64).contains(&report.channels) {
        return Err(invalid);
    }
    let first_window = u64::from((4 * report.rate + 5) / 10);
    if report.frames < first_window {
        return Err(TooShort(take));
    }
    let levels = [
        report.integrated_lufs,
        report.momentary_lufs,
        report.max_momentary_lufs,
        report.short_term_lufs,
        report.max_short_term_lufs,
        report.range_lu,
        report.sample_peak_dbfs,
        report.true_peak_dbtp,
    ];
    if levels.into_iter().flatten().any(|v| !v.is_finite())
        || report.range_lu.is_some_and(|v| v < 0.0)
        || report.momentary_lufs > report.max_momentary_lufs
        || report.short_term_lufs > report.max_short_term_lufs
        || (report.frames < 3 * u64::from(report.rate)
            && (report.max_short_term_lufs.is_some() || report.range_lu.is_some()))
    {
        return Err(invalid);
    }
    let Some(integrated_lufs) = report.integrated_lufs else {
        return Err(if report.max_momentary_lufs.is_some_and(|m| m > -70.0) {
            incomplete
        } else {
            TooQuiet(take)
        });
    };
    let max = report.max_momentary_lufs.ok_or(incomplete)?;
    let sample = report.sample_peak_dbfs.ok_or(incomplete)?;
    let true_peak_dbtp = report.true_peak_dbtp.ok_or(incomplete)?;
    // The final M or S may itself be silent. A valid integrated reading
    // implies some nonzero 3 s window only when that duration is available.
    if report.frames >= 3 * u64::from(report.rate) && report.max_short_term_lufs.is_none() {
        return Err(incomplete);
    }
    if integrated_lufs < -70.0
        || integrated_lufs > max + 1e-8
        || sample > true_peak_dbtp
        || sample < 20.0 * f64::from(f32::from_bits(1)).log10()
        || sample > 20.0 * f64::from(f32::MAX).log10()
        || !10.0_f64.powf(true_peak_dbtp / 20.0).is_finite()
        || !10.0_f64.powf(max / 10.0).is_finite()
    {
        return Err(invalid);
    }
    Ok(TakePlan {
        frames: report.frames,
        integrated_lufs,
        true_peak_dbtp,
        gain_db: 0.0,
        gain_linear: 1.0,
    })
}

/// Use the quieter integrated level. If a ceiling binds, apply exactly the
/// same additional attenuation to both takes. Recheck the rendered samples
/// with [ComparisonPlan::verify] before relying on either forecast.
pub fn plan(
    a: &LoudnessReport,
    b: &LoudnessReport,
    fps: [u32; 2],
    ceiling_dbtp: Option<f64>,
) -> Result<ComparisonPlan, ComparisonError> {
    use ComparisonError::*;
    if ceiling_dbtp.is_some_and(|v| !v.is_finite()) {
        return Err(InvalidCeiling);
    }
    if a.rate != b.rate {
        return Err(DifferentRates);
    }
    if a.channels != b.channels {
        return Err(DifferentChannelCounts);
    }
    let rate = a.rate;
    let channels = a.channels;
    let mut a = read(Take::A, a)?;
    let mut b = read(Take::B, b)?;

    let level = |take: TakePlan| MeasuredLevel {
        frames: take.frames,
        integrated_lufs: take.integrated_lufs,
    };
    let balance = match_levels(rate, level(a), level(b), Some(fps))?;
    a.gain_db = balance.a.gain_db;
    b.gain_db = balance.b.gain_db;
    let peak = (a.true_peak_dbtp + a.gain_db).max(b.true_peak_dbtp + b.gain_db);
    let common_gain_db = match ceiling_dbtp {
        // Small shared margin for rounding the products to f32. It is not
        // a guarantee for downstream signal processing or a new sample rate.
        Some(limit) if peak > limit => limit - peak - 0.00001,
        _ => 0.0,
    };
    let target_lufs = balance.target_lufs + common_gain_db;
    if target_lufs <= -70.0 {
        return Err(TargetBelowGate);
    }
    for take in [&mut a, &mut b] {
        take.gain_db += common_gain_db;
        take.gain_linear = 10.0_f64.powf(take.gain_db / 20.0);
    }
    Ok(ComparisonPlan {
        rate,
        channels,
        fps,
        a,
        b,
        change: balance.change,
        delta_samples: balance.delta_samples,
        delta_ms: balance.delta_ms,
        delta_video_frames: balance.delta_video_frames.ok_or(InvalidFrameRate)?,
        target_lufs,
        common_gain_db,
        ceiling_dbtp,
    })
}

impl ComparisonPlan {
    /// Compare newly measured output against this plan. A nonzero residual
    /// or exceeded ceiling is data for the caller, never an automatic retry.
    pub fn verify(
        &self,
        after_a: &LoudnessReport,
        after_b: &LoudnessReport,
    ) -> Result<Verification, ComparisonError> {
        let measure = |take, original: TakePlan, report: &LoudnessReport| {
            if report.rate != self.rate || report.channels != self.channels {
                return Err(ComparisonError::RenderFormatChanged(take));
            }
            if report.frames != original.frames {
                return Err(ComparisonError::RenderLengthChanged(take));
            }
            let actual = read(take, report)?;
            Ok(VerifiedTake {
                integrated_lufs: actual.integrated_lufs,
                true_peak_dbtp: actual.true_peak_dbtp,
                target_error_lu: actual.integrated_lufs - self.target_lufs,
                headroom_db: self.ceiling_dbtp.map(|limit| limit - actual.true_peak_dbtp),
            })
        };
        let a = measure(Take::A, self.a, after_a)?;
        let b = measure(Take::B, self.b, after_b)?;
        Ok(Verification {
            a,
            b,
            residual_lu: b.integrated_lufs - a.integrated_lufs,
            ceiling_met: self
                .ceiling_dbtp
                .map(|limit| a.true_peak_dbtp.max(b.true_peak_dbtp) <= limit),
        })
    }
}
