// SPDX-License-Identifier: GPL-3.0-or-later
//! Two-pass, offline Float32 normalization with one gain for all channels.
//!
//! Measure the unmodified range with a [LoudnessMeter], then call [plan]
//! instead of finishing the meter. Replay the same PCM with the same roles,
//! apply the gain once and measure the actual Float32 output with a fresh
//! meter. Only publish the output after [NormalizationPlan::verify] succeeds.
//! No limiting, compression, automatic retry or change of duration.

use super::gates::{GATE_LUFS, loudness};
use super::{LoudnessMeter, LoudnessReport};
use serde::Serialize;
use std::fmt;

/// The peak ceiling is strict. This tolerance concerns LUFS-I only.
pub const TARGET_TOLERANCE_LU: f64 = 0.01;

// Reserve a small margin for rounding the products to f32. It applies to
// this meter and to unchanged Float32 PCM, not subsequent codecs or SRC.
const MARGIN_DB: f64 = 0.0001;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalizationError {
    InvalidTarget,
    InvalidCeiling,
    TooShort,
    TooQuiet,
    CeilingBelowGate,
    InvalidGain,
    NonFiniteSample,
    RenderFormatChanged,
    RenderLengthChanged,
    InvalidReport,
    OutputBelowGate,
    PeakExceeded,
    TargetExceeded,
    UnexpectedPeaks,
}

impl fmt::Display for NormalizationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidTarget => "target loudness must be above -70 and at most 0 LUFS",
            Self::InvalidCeiling => "true peak ceiling must be above -70 and at most 0 dBTP",
            Self::TooShort => "normalization requires at least one full 400 ms window",
            Self::TooQuiet => "input has no integrated loudness above the absolute gate",
            Self::CeilingBelowGate => "no measurable loudness within the true peak limit",
            Self::InvalidGain => "invalid normalization gain",
            Self::NonFiniteSample => "non-finite sample before or after gain",
            Self::RenderFormatChanged => "normalization changed sample rate or channel count",
            Self::RenderLengthChanged => "normalization changed audio length",
            Self::InvalidReport => "incomplete or inconsistent normalization measurements",
            Self::OutputBelowGate => "normalized signal has no measurable integrated loudness",
            Self::PeakExceeded => "normalized true peak exceeds the requested ceiling",
            Self::TargetExceeded => "normalized loudness exceeds the target and tolerance",
            Self::UnexpectedPeaks => "measured peaks disagree with a gain-only Float32 render",
        })
    }
}

impl std::error::Error for NormalizationError {}

/// Source measurement, request and one gain for the complete range.
/// The prediction takes both integrated loudness gates into account.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[non_exhaustive]
pub struct NormalizationPlan {
    pub before: LoudnessReport,
    pub target_lufs: f64,
    pub ceiling_dbtp: f64,
    pub gain_db: f64,
    pub gain_linear: f64,
    pub predicted_lufs: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Within [TARGET_TOLERANCE_LU] of the target.
    TargetMet,
    /// Quieter than requested because the peak ceiling binds.
    PeakLimited,
    /// Quieter due to a change in the contributing loudness windows.
    GateLimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Verification {
    /// Measured output LUFS-I minus requested target.
    pub target_error_lu: f64,
    /// Requested ceiling minus measured output true peak. Always nonnegative.
    pub headroom_db: f64,
    pub outcome: Outcome,
}

#[derive(Clone, Copy)]
struct Choice {
    gain_db: f64,
    predicted_lufs: f64,
}

// For each possible number k of windows passing the absolute gate, their
// mean and therefore their relative gate are fixed before gain. Increasing k
// only adds quieter windows, so the relative threshold cannot increase. Both
// prefixes advance once through the descending list, even when gates jump.
// Within each interval loudness has slope one in dB. Search all intervals
// because the jumps between them need not preserve monotonicity.
fn choose(powers: &mut [f64], target: f64, limit: f64, nominal: f64) -> Option<Choice> {
    powers.sort_unstable_by(|a, b| b.total_cmp(a));
    let mut best: Option<Choice> = None;
    let mut absolute_sum = 0.0;
    let mut relative_sum = 0.0;
    let mut survivors = 0;
    for (i, &power) in powers.iter().enumerate() {
        absolute_sum += power;
        let k = i + 1;
        if powers.get(k) == Some(&power) {
            continue;
        }
        let lower = GATE_LUFS - loudness(power)?;
        if lower >= limit {
            break;
        }
        let threshold = absolute_sum / k as f64 / 10.0;
        while survivors < k && powers[survivors] > threshold {
            relative_sum += powers[survivors];
            survivors += 1;
        }
        let base = loudness(relative_sum / survivors as f64)?;
        let mut gain = (target - base).min(limit);
        if let Some(&next) = powers.get(k) {
            // The next window would enter at the upper boundary. Prefer
            // the interior, allowing for Float32 rounding at that boundary.
            let upper = GATE_LUFS - loudness(next)?;
            gain = gain.min(upper - MARGIN_DB.min((upper - lower) * 0.5));
        }
        if gain <= lower {
            continue;
        }
        let predicted = base + gain;
        if best.is_none_or(|b| {
            predicted > b.predicted_lufs + 1e-10
                || ((predicted - b.predicted_lufs).abs() <= 1e-10
                    && (gain - nominal).abs() < (b.gain_db - nominal).abs())
        }) {
            best = Some(Choice {
                gain_db: gain,
                predicted_lufs: predicted,
            });
        }
    }
    best
}

fn validate_request(target_lufs: f64, ceiling_dbtp: f64) -> Result<(), NormalizationError> {
    use NormalizationError::*;
    if !(target_lufs > GATE_LUFS && target_lufs <= 0.0) {
        return Err(InvalidTarget);
    }
    if !(ceiling_dbtp > GATE_LUFS && ceiling_dbtp <= 0.0) {
        return Err(InvalidCeiling);
    }
    Ok(())
}

/// Consume an unfinished input meter. Both arguments must be finite and in
/// (-70, 0]. The input itself must have a measurable integrated loudness.
/// Sorting the retained positive 400 ms powers needs no second copy of PCM.
pub fn plan(
    meter: LoudnessMeter,
    target_lufs: f64,
    ceiling_dbtp: f64,
) -> Result<NormalizationPlan, NormalizationError> {
    use NormalizationError::*;
    validate_request(target_lufs, ceiling_dbtp)?;
    if meter.frames < u64::from((4 * meter.rate + 5) / 10) {
        return Err(TooShort);
    }
    let (before, mut powers) = meter.finish_with_powers();
    let original = before.integrated_lufs.ok_or(TooQuiet)?;
    let peak = before.true_peak_dbtp.ok_or(InvalidReport)?;
    let nominal = target_lufs - original;
    let choice = if nominal == 0.0 && peak <= ceiling_dbtp {
        // Bit-identical replay needs neither a peak margin nor reordering
        // the sums used to produce the original integrated reading.
        Choice {
            gain_db: 0.0,
            predicted_lufs: original,
        }
    } else {
        choose(
            &mut powers,
            // A request one ulp above -70 could round below the gate on
            // output. Keep a margin well inside TARGET_TOLERANCE_LU.
            target_lufs.max(GATE_LUFS + MARGIN_DB),
            ceiling_dbtp - peak - MARGIN_DB,
            nominal,
        )
        .ok_or(CeilingBelowGate)?
    };
    Ok(NormalizationPlan {
        before,
        target_lufs,
        ceiling_dbtp,
        gain_db: choice.gain_db,
        gain_linear: 10.0_f64.powf(choice.gain_db / 20.0),
        predicted_lufs: choice.predicted_lufs,
    })
}

impl NormalizationPlan {
    fn validate_gain(&self) -> Result<(), NormalizationError> {
        if !self.gain_db.is_finite()
            || !self.gain_linear.is_finite()
            || self.gain_linear <= 0.0
            || (20.0 * self.gain_linear.log10() - self.gain_db).abs() > 1e-8
        {
            return Err(NormalizationError::InvalidGain);
        }
        Ok(())
    }

    /// Multiply a slice of original samples once, in f64, then round to
    /// f32. Works on interleaved or individual channel buffers. A rejected
    /// slice remains unchanged. This operation never clamps a sample.
    pub fn apply(&self, samples: &mut [f32]) -> Result<(), NormalizationError> {
        self.validate_gain()?;
        let scale = |x: f32| (f64::from(x) * self.gain_linear) as f32;
        if samples.iter().any(|&x| !scale(x).is_finite()) {
            return Err(NormalizationError::NonFiniteSample);
        }
        for x in samples {
            *x = scale(*x);
        }
        Ok(())
    }

    /// Check the final Float32 render. Peak checks can catch incorrect gain
    /// or different audio but cannot identify the original media or layout.
    pub fn verify(&self, after: &LoudnessReport) -> Result<Verification, NormalizationError> {
        use NormalizationError::*;
        validate_request(self.target_lufs, self.ceiling_dbtp)?;
        self.validate_gain()?;
        if after.rate != self.before.rate || after.channels != self.before.channels {
            return Err(RenderFormatChanged);
        }
        if after.frames != self.before.frames {
            return Err(RenderLengthChanged);
        }
        let integrated = after.integrated_lufs.ok_or(OutputBelowGate)?;
        let sample = after.sample_peak_dbfs.ok_or(InvalidReport)?;
        let peak = after.true_peak_dbtp.ok_or(InvalidReport)?;
        let max_m = after.max_momentary_lufs.ok_or(InvalidReport)?;
        let readings = [
            Some(self.predicted_lufs),
            self.before.sample_peak_dbfs,
            self.before.true_peak_dbtp,
            self.before.integrated_lufs,
            after.integrated_lufs,
            after.sample_peak_dbfs,
            after.true_peak_dbtp,
            after.momentary_lufs,
            after.short_term_lufs,
            after.max_momentary_lufs,
            after.max_short_term_lufs,
            after.range_lu,
        ];
        if readings.into_iter().flatten().any(|v| !v.is_finite())
            || sample > peak
            || integrated < GATE_LUFS
            || integrated > max_m + 1e-8
            || after.momentary_lufs > after.max_momentary_lufs
            || after.short_term_lufs > after.max_short_term_lufs
            || after.range_lu.is_some_and(|r| r < 0.0)
            || (after.frames >= 3 * u64::from(after.rate)) != after.max_short_term_lufs.is_some()
            || (after.max_short_term_lufs.is_none() && after.range_lu.is_some())
        {
            return Err(InvalidReport);
        }
        let headroom_db = self.ceiling_dbtp - peak;
        if headroom_db < 0.0 {
            return Err(PeakExceeded);
        }
        let target_error_lu = integrated - self.target_lufs;
        if target_error_lu > TARGET_TOLERANCE_LU {
            return Err(TargetExceeded);
        }
        for (original, measured) in [
            (self.before.sample_peak_dbfs, sample),
            (self.before.true_peak_dbtp, peak),
        ] {
            let expected = original.ok_or(InvalidReport)? + self.gain_db;
            if (measured - expected).abs() > MARGIN_DB {
                return Err(UnexpectedPeaks);
            }
        }
        let outcome = if target_error_lu.abs() <= TARGET_TOLERANCE_LU {
            Outcome::TargetMet
        } else if (integrated - self.predicted_lufs).abs() > TARGET_TOLERANCE_LU
            || headroom_db > 2.0 * MARGIN_DB
        {
            Outcome::GateLimited
        } else {
            Outcome::PeakLimited
        };
        Ok(Verification {
            target_error_lu,
            headroom_db,
            outcome,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Directly scale the powers, then gate in the original order. This
    // independent check uses neither sorted prefixes nor interval boundaries.
    fn trial(powers: &[f64], gain: f64) -> Option<f64> {
        let factor = 10.0_f64.powf(gain / 10.0);
        let absolute = 10.0_f64.powf((-70.0 + 0.691) / 10.0);
        let mean = |threshold: f64| {
            let mut n = 0;
            let mut sum = 0.0;
            for x in powers {
                let output = x * factor;
                if output > threshold {
                    n += 1;
                    sum += output;
                }
            }
            (n > 0).then(|| sum / f64::from(n))
        };
        let relative = mean(absolute)? * 0.1;
        loudness(mean(absolute.max(relative))?)
    }

    #[test]
    fn interval_search_matches_regating_and_beats_a_gain_sweep() {
        let patterns = [
            vec![1.0, 0.05, 0.05, 0.0007, 0.0001, 0.0001],
            vec![1.0, 0.16, 0.16, 1.0, 0.16, 1e-10, 0.019],
            (0..43).map(|i| 0.757_f64.powi((i * 13) % 43)).collect(),
        ];
        for powers in patterns {
            for target in [-69.95, -65.0, -57.0, -41.0, -23.0, -1.0] {
                for limit in [-69.0, -65.0, -62.0, -58.5, -37.0, -7.0, 4.0] {
                    let picked = choose(&mut powers.clone(), target, limit, 0.0).unwrap();
                    let actual = trial(&powers, picked.gain_db).unwrap();
                    assert!(picked.gain_db <= limit);
                    assert!(actual <= target + 1e-8);
                    assert!((actual - picked.predicted_lufs).abs() < 1e-8);
                    for i in 0..=750 {
                        if let Some(level) = trial(&powers, limit - f64::from(i) / 10.0)
                            && level <= target
                        {
                            assert!(actual >= level - MARGIN_DB - 1e-8);
                        }
                    }
                }
            }
        }
    }
}
