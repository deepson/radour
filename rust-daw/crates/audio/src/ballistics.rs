// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * Peak display adapted from Ardour 9.8 meter.cc, GPL-2.0-or-later.
 * https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/meter.cc
 * Copyright (C) 2006-2016 David Robillard <d@drobilla.net>
 * Copyright (C) 2007-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2009-2011 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2013-2020 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2015-2016 Len Ovens <len@ovenwerks.net>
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
//! Audio strip and Meterbridge levels. Prepare a [MeterBank] per metering
//! point outside the audio thread. Processing, settings changes, reads and
//! resets require exclusive ownership and use no locks, allocation or I/O.
//! Pass copies of [MeterReading] through a preallocated queue to the UI.
//! After a change of signal source, reset the bank at a block boundary.
//!
//! See doc/lab/lanes/ballistics-03.md for native comparisons and differences.

mod detector;
mod midi;

pub use midi::MidiActivity;

use detector::{Detector, Mode};
use serde::Serialize;
use std::fmt;
use std::time::Duration;

/// GUI names. Peak and Peak0 differ only in scale. Rms and the K scales
/// share the sine-referenced K detector. DIN and Nordic use IEC I.
/// BBC and EBU use IEC II. Display calibration belongs to the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MeterKind {
    Peak,
    Peak0,
    Rms,
    Din,
    Nordic,
    Bbc,
    Ebu,
    K20,
    K14,
    K12,
    Vu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MeterSettings {
    pub kind: MeterKind,
    /// Temporary indicator mark, disabled at zero and for K/RMS scales.
    pub hold_ms: u16,
    /// Digital peak release in tenths of a decibel per second. Zero
    /// disables smoothing, leaving only the short peak integration buffer.
    pub falloff_tenths: u16,
}

impl Default for MeterSettings {
    fn default() -> Self {
        Self {
            kind: MeterKind::Peak,
            hold_ms: 4000,
            falloff_tenths: 133,
        }
    }
}

/// Read once per display update. Raw interval levels are linear amplitudes.
/// The display traces below -120 dBFS are absent, matching the native
/// console bridge. Neither raw peaks nor max_peak_dbfs use that cutoff.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct MeterReading {
    /// PCM frames in this read interval, zero after an idle-time update.
    pub frames: u64,
    /// Exact largest absolute sample over this read interval.
    pub sample_peak: f32,
    /// Arithmetic RMS over this read interval, without sine compensation.
    pub rms: f32,
    /// Largest absolute sample since reset_max or reset.
    pub max_sample_peak: f32,
    /// Digital peak with 21 ms block integration and configured falloff.
    pub peak_dbfs: Option<f32>,
    /// Selected strip indicator before scale or lineup correction.
    pub level_dbfs: Option<f32>,
    /// Latched sample maximum, absent if there was no nonzero sample.
    pub max_peak_dbfs: Option<f32>,
    /// Temporary mark on the selected indicator.
    pub held_dbfs: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterError {
    InvalidRate,
    InvalidChannelCount,
    InvalidChannel,
    InvalidMidiCapacity,
    InvalidMidiEvent { index: usize },
    BlockShape,
    NonFiniteSample { frame: usize, channel: usize },
    FrameOverflow,
}

impl fmt::Display for MeterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRate => f.write_str("meter rate must be 8000–384000 Hz"),
            Self::InvalidChannelCount => f.write_str("meter bank requires 1–64 channels"),
            Self::InvalidChannel => f.write_str("meter channel out of range"),
            Self::InvalidMidiCapacity => f.write_str("MIDI buffer capacity must be positive"),
            Self::InvalidMidiEvent { index } => {
                write!(f, "invalid MIDI activity event at index {index}")
            }
            Self::BlockShape => f.write_str("meter buffer shape does not match the channel layout"),
            Self::NonFiniteSample { frame, channel } => write!(
                f,
                "non-finite sample at block frame {frame}, channel {channel}"
            ),
            Self::FrameOverflow => f.write_str("meter frame count overflow"),
        }
    }
}

impl std::error::Error for MeterError {}

fn db(x: f32) -> Option<f32> {
    (x > 0.0).then(|| 20.0 * x.log10())
}

fn display(value: Option<f32>) -> Option<f32> {
    value.filter(|&level| level >= -120.0)
}

#[derive(Clone, Copy, Default)]
struct Interval {
    frames: u64,
    sum: f64,
    peak: f32,
    indicator: f32,
    read: bool,
}

#[derive(Clone, Copy, Default)]
struct Hold {
    level: Option<f32>,
    remaining: u64,
}

#[derive(Clone, Copy)]
enum Release {
    Off,
    Native(f32),
    Elapsed(f64),
}

impl Release {
    fn callback(rate: u32, speed: u16, frames: u32) -> Self {
        // Keep Ardour rounding for ordinary buffers and presets. On tiny
        // blocks or rates below the slowest preset, rounding each tick
        // to f32 can visibly shift the envelope, or even freeze it.
        if frames < 64 || speed < 66 {
            Self::elapsed(rate, speed, u64::from(frames))
        } else {
            Self::Native(f32::from(speed) / 10.0 * frames as f32 / rate as f32)
        }
    }

    fn elapsed(rate: u32, speed: u16, frames: u64) -> Self {
        if speed == 0 {
            Self::Off
        } else {
            Self::Elapsed(f64::from(speed) * frames as f64 / (10.0 * f64::from(rate)))
        }
    }
}

impl Hold {
    fn advance(&mut self, frames: u64) {
        self.remaining = self.remaining.saturating_sub(frames);
        if self.remaining == 0 {
            self.level = None;
        }
    }

    fn observe(&mut self, level: Option<f32>, span: u64) {
        if span != 0 && level.is_some() && level >= self.level {
            self.level = level;
            self.remaining = span;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Channel {
    interval: Interval,
    maximum: f32,
    buffer: f32,
    peak_db: Option<f64>,
    detector: Detector,
    hold: Hold,
}

impl Channel {
    fn reset_max(&mut self) {
        *self = Self {
            detector: self.detector,
            ..Self::default()
        };
    }

    fn fall(&mut self, release: Release) {
        self.peak_db = self.peak_db.and_then(|level| {
            let next = match release {
                Release::Off => return None,
                Release::Native(step) => f64::from(level as f32 - step),
                Release::Elapsed(step) => level - step,
            };
            ((next as f32) >= -120.0).then_some(next)
        });
    }

    fn read(&mut self, mode: Mode) -> MeterReading {
        let w = &mut self.interval;
        w.read = true;
        MeterReading {
            frames: w.frames,
            sample_peak: w.peak,
            rms: if w.frames == 0 {
                0.0
            } else {
                (w.sum / w.frames as f64).sqrt() as f32
            },
            max_sample_peak: self.maximum,
            peak_dbfs: self.peak_db.map(|db| db as f32),
            level_dbfs: if matches!(mode, Mode::Peak) {
                self.peak_db.map(|db| db as f32)
            } else {
                display(db(w.indicator))
            },
            max_peak_dbfs: db(self.maximum),
            held_dbfs: self.hold.level,
        }
    }
}

pub struct MeterBank {
    rate: u32,
    settings: MeterSettings,
    mode: Mode,
    channels: Box<[Channel]>,
    buffer_frames: u64,
    idle_remainder: u64,
}

impl MeterBank {
    /// Allocate per-channel filter and peak states. Construct and drop this
    /// object outside the callback, then reuse it for the life of the strip.
    pub fn new(rate: u32, channels: u16, settings: MeterSettings) -> Result<Self, MeterError> {
        if !(8000..=384000).contains(&rate) {
            return Err(MeterError::InvalidRate);
        }
        if !(1..=64).contains(&channels) {
            return Err(MeterError::InvalidChannelCount);
        }
        Ok(Self {
            rate,
            settings,
            mode: Mode::new(settings.kind, rate),
            channels: vec![Channel::default(); usize::from(channels)].into_boxed_slice(),
            buffer_frames: 0,
            idle_remainder: 0,
        })
    }

    pub fn settings(&self) -> MeterSettings {
        self.settings
    }

    /// Changing type clears the selected detector. The independent peak
    /// trace and latched maximum survive. Changing a setting clears holds.
    pub fn set_settings(&mut self, settings: MeterSettings) {
        if self.settings == settings {
            return;
        }
        for ch in &mut self.channels {
            if self.settings.kind != settings.kind {
                ch.detector = Detector::default();
                ch.interval.indicator = 0.0;
            }
            ch.hold = Hold::default();
        }
        self.mode = Mode::new(settings.kind, self.rate);
        self.settings = settings;
    }

    /// One slice per channel, all the same length. An invalid block leaves
    /// every meter untouched. Frames and channel numbers start at zero.
    pub fn process_planar(&mut self, input: &[&[f32]]) -> Result<(), MeterError> {
        if input.len() != self.channels.len() || input.iter().any(|b| b.len() != input[0].len()) {
            return Err(MeterError::BlockShape);
        }
        self.process(input[0].len(), false, |i, ch| input[ch][i])
    }

    /// Interleaved whole frames, with the same error semantics as planar.
    pub fn process_interleaved(&mut self, input: &[f32]) -> Result<(), MeterError> {
        let channels = self.channels.len();
        if !input.len().is_multiple_of(channels) {
            return Err(MeterError::BlockShape);
        }
        self.process(input.len() / channels, false, |i, ch| {
            input[i * channels + ch]
        })
    }

    /// A real audio callback known to be silent. This clears the short peak
    /// buffer, as Ardour does for AudioBuffer::silent(). For a transport
    /// pause with no callbacks use [Self::advance_idle] instead.
    pub fn process_silence(&mut self, frames: usize) -> Result<(), MeterError> {
        self.process(frames, true, |_, _| 0.0)
    }

    fn process(
        &mut self,
        frames: usize,
        silent: bool,
        sample: impl Fn(usize, usize) -> f32,
    ) -> Result<(), MeterError> {
        if frames == 0 {
            return Ok(());
        }
        let count = u32::try_from(frames).map_err(|_| MeterError::FrameOverflow)?;
        for (c, ch) in self.channels.iter().enumerate() {
            if !ch.interval.read && ch.interval.frames.checked_add(u64::from(count)).is_none() {
                return Err(MeterError::FrameOverflow);
            }
            if !silent {
                for frame in 0..frames {
                    if !sample(frame, c).is_finite() {
                        return Err(MeterError::NonFiniteSample { frame, channel: c });
                    }
                }
            }
        }
        // A callback contributes an integer frame count. It must not
        // discard elapsed sub-frame time carried by the idle clock.
        self.buffer_frames += u64::from(count);
        let release_buffer = self.buffer_frames > u64::from(self.rate) * 21 / 1000;
        let falloff = Release::callback(self.rate, self.settings.falloff_tenths, count);
        let hold = (u64::from(self.settings.hold_ms) * u64::from(self.rate)).div_ceil(1000);
        let mode = self.mode;
        for (c, ch) in self.channels.iter_mut().enumerate() {
            if ch.interval.read {
                ch.interval = Interval::default();
            }
            ch.detector.begin(mode);
            let mut indicator = 0.0_f32;
            let mut peak = 0.0_f32;
            let mut sum = 0.0_f64;
            // Digital peak has no filter history to flush. Its known-zero
            // blocks cost one update per channel regardless of duration.
            if !silent || !matches!(mode, Mode::Peak) {
                for i in 0..frames {
                    let x = sample(i, c).abs();
                    peak = peak.max(x);
                    sum += f64::from(x) * f64::from(x);
                    indicator = indicator.max(ch.detector.feed(mode, x));
                }
            }
            indicator = ch.detector.end(mode, frames, indicator);
            ch.interval.peak = ch.interval.peak.max(peak);
            ch.interval.sum += sum;
            ch.interval.frames += u64::from(count);
            ch.interval.indicator = ch.interval.indicator.max(indicator);
            ch.maximum = ch.maximum.max(peak);
            ch.buffer = if silent {
                0.0
            } else {
                ch.buffer.max(peak).min(100.0)
            };
            ch.fall(falloff);
            let buffered = display(db(ch.buffer)).map(f64::from);
            if buffered > ch.peak_db {
                ch.peak_db = buffered;
            }
            if release_buffer {
                ch.buffer = 0.0;
            }
            ch.hold.advance(u64::from(count));
            if hold > 0 {
                let level = match mode {
                    Mode::Peak => ch.peak_db.map(|db| db as f32),
                    Mode::K(_) => None,
                    _ => display(db(indicator)),
                };
                ch.hold.observe(level, hold);
            }
        }
        if release_buffer {
            self.buffer_frames = 0;
        }
        Ok(())
    }

    /// When no PCM is arriving, consume elapsed time once, never in addition
    /// to audio callbacks. The current level is sampled at the end of the gap.
    /// Pending interval readings are discarded, the latched maximum remains.
    /// Fractional frames carry over between idle ticks, even when whole
    /// audio frames arrive between pauses. A full reset clears this clock.
    pub fn advance_idle(&mut self, elapsed: Duration) {
        let ticks = elapsed.as_nanos() * u128::from(self.rate) + u128::from(self.idle_remainder);
        self.idle_remainder = (ticks % 1_000_000_000) as u64;
        let elapsed_frames = ticks / 1_000_000_000;
        // At saturation every release has ended. Preserve the low two
        // bits so the next real sample still has its correct group phase.
        let frames =
            u64::try_from(elapsed_frames).unwrap_or((u64::MAX - 3) | (elapsed_frames as u64 & 3));
        if frames == 0 {
            return;
        }
        self.buffer_frames = 0;
        let falloff = Release::elapsed(self.rate, self.settings.falloff_tenths, frames);
        for ch in &mut self.channels {
            ch.interval = Interval {
                indicator: ch.detector.idle(self.mode, frames),
                read: true,
                ..Interval::default()
            };
            ch.buffer = 0.0;
            ch.fall(falloff);
            ch.hold.advance(frames);
        }
    }

    /// Highest detector reading since the previous read of this channel.
    /// Repeated reads without new PCM or elapsed time are idempotent.
    pub fn read(&mut self, channel: usize) -> Result<MeterReading, MeterError> {
        let mode = self.mode;
        Ok(self.channel(channel)?.read(mode))
    }

    pub fn read_all(&mut self, output: &mut [MeterReading]) -> Result<(), MeterError> {
        if output.len() != self.channels.len() {
            return Err(MeterError::BlockShape);
        }
        for (ch, out) in self.channels.iter_mut().zip(output) {
            *out = ch.read(self.mode);
        }
        Ok(())
    }

    fn channel(&mut self, channel: usize) -> Result<&mut Channel, MeterError> {
        self.channels
            .get_mut(channel)
            .ok_or(MeterError::InvalidChannel)
    }

    /// Clear all state, including filters, when moving the metering point.
    pub fn reset(&mut self) {
        self.channels.fill(Channel::default());
        self.buffer_frames = 0;
        self.idle_remainder = 0;
    }

    pub fn reset_channel(&mut self, channel: usize) -> Result<(), MeterError> {
        *self.channel(channel)? = Channel::default();
        Ok(())
    }

    /// Acknowledge overages and clear peak traces and holds on all channels.
    /// The current detector continues with its existing filter state.
    pub fn reset_max(&mut self) {
        for channel in &mut self.channels {
            channel.reset_max();
        }
    }

    pub fn reset_max_channel(&mut self, channel: usize) -> Result<(), MeterError> {
        self.channel(channel)?.reset_max();
        Ok(())
    }

    pub fn reset_hold(&mut self) {
        for channel in &mut self.channels {
            channel.hold = Hold::default();
        }
    }

    pub fn reset_hold_channel(&mut self, channel: usize) -> Result<(), MeterError> {
        self.channel(channel)?.hold = Hold::default();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_peak_block_skips_all_sample_accesses_and_updates_every_clock() {
        for kind in [MeterKind::Peak, MeterKind::Peak0] {
            let settings = MeterSettings {
                kind,
                ..MeterSettings::default()
            };
            let mut bank = MeterBank::new(192000, 64, settings).unwrap();
            bank.process_interleaved(&[1.; 64]).unwrap();
            bank.read_all(&mut [MeterReading::default(); 64]).unwrap();
            bank.process(u32::MAX as usize, true, |_, _| {
                panic!("silent peak block sampled the input")
            })
            .unwrap();
            for channel in 0..64 {
                let row = bank.read(channel).unwrap();
                assert_eq!(row.frames, u64::from(u32::MAX));
                assert_eq!((row.sample_peak, row.rms), (0., 0.));
                assert_eq!(row.max_sample_peak, 1.);
                assert_eq!((row.level_dbfs, row.held_dbfs), (None, None));
            }
        }
    }
}
