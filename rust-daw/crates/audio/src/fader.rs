// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-AMP. Audio DSP adapted from Ardour 9.8, GPL-2.0-or-later.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/amp.cc
// Thresholds from libs/ardour/ardour/dB.h at the same revision.
/*
 * Copyright (C) 2006-2016 David Robillard <d@drobilla.net>
 * Copyright (C) 2007-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2009-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2013-2018 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2014-2015 Ben Loftis <ben@harrisonconsoles.com>
 * Copyright (C) 2016 Tim Mayberry <mojofunk@gmail.com>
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
//! In-place audio gain for one trim or fader. Give each stage its own
//! [Fader] and pass the resolved linear coefficients in processing order.
//! Loading saved static gain as both initial and target avoids a fade-in.
//! The caller resolves control limits, automation curves and VCA masters.
//! Trim and fader need separate passes to retain rounding at each stage.
//! The manual path follows Amp::apply_gain(BufferSet&) and Amp::run.
//! Automation follows Amp::setup_gain_automation and the per-sample path
//! in Amp::run for unit-speed playback. MIDI and control events stay with
//! the caller. The processor neither generates nor persists control data.
//! Arithmetic follows ordinary Rust floating-point operations by default.
//! To emulate Ardour's default x86-64 denormal handling, construct a stage
//! with [Fader::new] and then call [Fader::with_ftz_daz].
//! This module changes only PCM and private filter state, without allocation,
//! locks, or I/O. See tools/lab/perf/fader_vectors.py for Waf comparisons.

use std::fmt;

const SMALL: f32 = 1e-7;
// GAIN_COEFF_DELTA is a C++ double literal. Round the difference as float
// before widening. The nearest f32 to 1e-5 lies just below the threshold.
const DELTA: f64 = 1e-5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaderError {
    InvalidSampleRate,
    InvalidGain,
    NoChannels,
    ChannelLength { channel: usize },
    AutomationLength,
    FrameOverflow,
    PositionOverflow,
    InvalidAutomation { frame: usize },
    NonFiniteSample { channel: usize, frame: usize },
    InsufficientHeadroom { channel: usize, frame: usize },
}

impl fmt::Display for FaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate => f.write_str("fader rate must be 8000–384000 Hz"),
            Self::InvalidGain => f.write_str("gain must be finite"),
            Self::NoChannels => f.write_str("fader requires at least one audio channel"),
            Self::ChannelLength { channel } => write!(f, "unexpected length of channel {channel}"),
            Self::AutomationLength => f.write_str("automation requires one coefficient per frame"),
            Self::FrameOverflow => f.write_str("fader frame count overflow"),
            Self::PositionOverflow => f.write_str("automation end position overflow"),
            Self::InvalidAutomation { frame } => {
                write!(f, "invalid gain or gain span at frame {frame}")
            }
            Self::NonFiniteSample { channel, frame } => {
                write!(f, "non-finite sample at channel {channel}, frame {frame}")
            }
            Self::InsufficientHeadroom { channel, frame } => write!(
                f,
                "sample at channel {channel}, frame {frame} may overflow at peak gain"
            ),
        }
    }
}

impl std::error::Error for FaderError {}

/// One state shared by all channels, copied only at a block boundary.
/// An error leaves both the previous state and every input sample intact.
/// An empty block on a valid layout never changes the state.
#[derive(Debug, Clone)]
pub struct Fader<const FLUSH: bool = false> {
    alpha: f32,
    gain: f32,
    next_sample: Option<i64>,
}

impl Fader {
    /// Start immediately at a finite signed linear coefficient. Supported
    /// sample rates span 8000–384000 Hz, with up to u32::MAX frames per call.
    pub fn new(sample_rate: u32, initial_gain: f32) -> Result<Self, FaderError> {
        if !(8000..=384000).contains(&sample_rate) {
            return Err(FaderError::InvalidSampleRate);
        }
        check_gain(initial_gain)?;
        Ok(Self {
            alpha: 156.825 / sample_rate as f32,
            gain: initial_gain,
            next_sample: None,
        })
    }

    /// Opt in to local flush-to-zero and denormals-are-zero arithmetic.
    /// This preserves signed zeros and never writes to the processor's
    /// floating-point control register. A unity bypass still copies bits
    /// unchanged. Both modes specialize at compile time.
    pub fn with_ftz_daz(self) -> Fader<true> {
        Fader {
            alpha: self.alpha,
            gain: self.gain,
            next_sample: self.next_sample,
        }
    }
}

impl<const FLUSH: bool> Fader<FLUSH> {
    #[inline]
    fn value(x: f32) -> f32 {
        if FLUSH && x.is_subnormal() {
            0_f32.copysign(x)
        } else {
            x
        }
    }

    /// Smoothed coefficient to be used at the next contiguous sample.
    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    /// Set a static coefficient immediately and forget automation continuity.
    pub fn reset(&mut self, gain: f32) -> Result<(), FaderError> {
        check_gain(gain)?;
        self.gain = gain;
        self.next_sample = None;
        Ok(())
    }

    /// Apply a scalar target to equal-length planar channels. A change at
    /// or above Ardour's threshold uses the 25 Hz one-pole transition.
    /// Preflight requires finite PCM with headroom at the block's peak
    /// coefficient. Values outside ±1 are allowed and never clipped.
    pub fn process(&mut self, channels: &mut [&mut [f32]], target: f32) -> Result<(), FaderError> {
        let frames = frame_count(channels)?;
        self.manual(channels, frames, target)
    }

    /// Advance exactly like [Self::process] on a block of known zeros.
    pub fn advance_silence(&mut self, frames: usize, target: f32) -> Result<(), FaderError> {
        self.manual(&mut [], frames, target)
    }

    fn manual(
        &mut self,
        channels: &mut [&mut [f32]],
        frames: usize,
        target: f32,
    ) -> Result<(), FaderError> {
        check_gain(target)?;
        if frames > u32::MAX as usize {
            return Err(FaderError::FrameOverflow);
        }
        if frames == 0 {
            return Ok(());
        }
        let transition = !close(self.gain, target);
        let peak = if transition {
            self.gain.abs().max(target.abs())
        } else {
            target.abs()
        };
        check_pcm(channels, peak)?;
        self.next_sample = None;
        if !transition {
            self.gain = target;
            if target.abs() < SMALL {
                for channel in channels {
                    channel.fill(0.);
                }
            } else if target != 1. {
                for channel in channels {
                    for sample in &mut **channel {
                        *sample = Self::value(Self::value(*sample) * target);
                    }
                }
            }
            return Ok(());
        }

        // Amp::apply_gain(BufferSet&) uses double for its accumulator and
        // product, but derives the pole and stores the final state as float.
        let mut gain = f64::from(Self::value(self.gain));
        let alpha = f64::from(self.alpha);
        let goal = f64::from(Self::value(target));
        for i in 0..frames {
            for channel in &mut *channels {
                channel[i] = Self::value((f64::from(Self::value(channel[i])) * gain) as f32);
            }
            let previous = gain;
            gain += alpha * (goal - gain);
            // On silence only the end state matters. Once the monotonically
            // approaching gain would snap to target, no further work is due.
            if channels.is_empty() && (gain == previous || close(gain as f32, target)) {
                break;
            }
        }
        self.gain = if close(gain as f32, target) {
            target
        } else {
            Self::value(gain as f32)
        };
        Ok(())
    }

    /// Apply resolved per-sample targets. The first automated block, a seek,
    /// or a transition from manual mode starts at the first new coefficient.
    /// Contiguous blocks carry filter state. Positions are signed sample
    /// indices and the end is exclusive. No curve resampling is performed.
    /// In addition to [Self::process] limits, each coefficient and the
    /// gain span including the initial state must be finite in f32.
    pub fn process_automated(
        &mut self,
        channels: &mut [&mut [f32]],
        start_sample: i64,
        gains: &[f32],
    ) -> Result<(), FaderError> {
        if frame_count(channels)? != gains.len() {
            return Err(FaderError::AutomationLength);
        }
        self.automated(channels, start_sample, gains)
    }

    /// Advance a per-sample envelope on silence, preserving seek detection.
    pub fn advance_silence_automated(
        &mut self,
        start_sample: i64,
        gains: &[f32],
    ) -> Result<(), FaderError> {
        self.automated(&mut [], start_sample, gains)
    }

    fn automated(
        &mut self,
        channels: &mut [&mut [f32]],
        start: i64,
        gains: &[f32],
    ) -> Result<(), FaderError> {
        let Some(&first) = gains.first() else {
            return Ok(());
        };
        let frames = u32::try_from(gains.len()).map_err(|_| FaderError::FrameOverflow)?;
        let end = start
            .checked_add(i64::from(frames))
            .ok_or(FaderError::PositionOverflow)?;
        let mut gain = if self.next_sample == Some(start) {
            self.gain
        } else {
            first
        };
        let (mut lo, mut hi) = (gain, gain);
        for (frame, &g) in gains.iter().enumerate() {
            lo = lo.min(g);
            hi = hi.max(g);
            // Every update subtracts two coefficients before multiplication.
            if !g.is_finite() || !(hi - lo).is_finite() {
                return Err(FaderError::InvalidAutomation { frame });
            }
        }
        check_pcm(channels, lo.abs().max(hi.abs()))?;

        // Amp::run uses float throughout the automated path and applies
        // the current gain before following the target for that frame.
        gain = Self::value(gain);
        for (frame, &target) in gains.iter().enumerate() {
            for channel in &mut *channels {
                channel[frame] = Self::value(Self::value(channel[frame]) * gain);
            }
            let delta = Self::value(Self::value(target) - gain);
            gain = Self::value(gain + Self::value(self.alpha * delta));
        }
        self.gain = if gain.abs() < SMALL { 0. } else { gain };
        self.next_sample = Some(end);
        Ok(())
    }
}

fn close(gain: f32, target: f32) -> bool {
    f64::from((gain - target).abs()) < DELTA
}

fn check_gain(gain: f32) -> Result<(), FaderError> {
    if gain.is_finite() {
        Ok(())
    } else {
        Err(FaderError::InvalidGain)
    }
}

fn frame_count(channels: &[&mut [f32]]) -> Result<usize, FaderError> {
    let n = channels.first().ok_or(FaderError::NoChannels)?.len();
    if let Some(channel) = channels.iter().position(|ch| ch.len() != n) {
        return Err(FaderError::ChannelLength { channel });
    }
    Ok(n)
}

fn check_pcm(channels: &[&mut [f32]], peak: f32) -> Result<(), FaderError> {
    let max = f64::from(f32::MAX) / f64::from(peak.max(1.));
    let mut limit = max as f32;
    if f64::from(limit) > max {
        limit = limit.next_down();
    }
    for (channel, pcm) in channels.iter().enumerate() {
        for (frame, sample) in pcm.iter().enumerate() {
            if !sample.is_finite() {
                return Err(FaderError::NonFiniteSample { channel, frame });
            }
            if sample.abs() > limit {
                return Err(FaderError::InsufficientHeadroom { channel, frame });
            }
        }
    }
    Ok(())
}
