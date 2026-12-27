// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * MIDI activity adapted from Ardour 9.8 meter.cc, GPL-2.0-or-later.
 * https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/meter.cc#L116-L143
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

use super::{MeterError, Release};
use std::time::Duration;

/// One MIDI port. Activity is in [0, 1], never dB. The input is a slice
/// of already-framed MIDI 1.0 messages with expanded status bytes. This
/// meter does not parse a stream or validate arbitrary MIDI payloads.
pub struct MidiActivity {
    rate: u32,
    falloff_tenths: u16,
    level: f64,
}

impl MidiActivity {
    pub fn new(rate: u32, falloff_tenths: u16) -> Result<Self, MeterError> {
        if !(8000..=384000).contains(&rate) {
            return Err(MeterError::InvalidRate);
        }
        Ok(Self {
            rate,
            falloff_tenths,
            level: 0.0,
        })
    }

    pub fn set_falloff(&mut self, falloff_tenths: u16) {
        self.falloff_tenths = falloff_tenths;
    }

    pub fn read(&self) -> f32 {
        self.level as f32
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
    }

    /// One block, events in timestamp order. Capacity is the original MIDI
    /// buffer capacity in bytes, not its current number of events. As in
    /// Evoral, a 0x9n message with velocity zero remains a Note On here.
    pub fn process(
        &mut self,
        frames: usize,
        capacity_bytes: usize,
        events: &[&[u8]],
    ) -> Result<f32, MeterError> {
        if capacity_bytes == 0 {
            return Err(MeterError::InvalidMidiCapacity);
        }
        if frames == 0 {
            return if events.is_empty() {
                Ok(self.read())
            } else {
                Err(MeterError::BlockShape)
            };
        }
        let frames = u32::try_from(frames).map_err(|_| MeterError::FrameOverflow)?;
        let mut activity = 0.0_f32;
        for (index, message) in events.iter().copied().enumerate() {
            match message {
                [0x90..=0x9f, 0..=127, velocity @ 0..=127] => {
                    activity = activity.max(f32::from(*velocity) / 127.0);
                }
                [0x80..=0x8f | 0xa0..=0xff, ..] => {
                    activity = (f64::from(activity) + 1.0 / capacity_bytes as f64).min(1.0) as f32;
                }
                _ => return Err(MeterError::InvalidMidiEvent { index }),
            }
        }
        if self.level < 1.0 / 512.0 {
            self.level = 0.0;
        } else {
            self.level = match Release::callback(self.rate, self.falloff_tenths, frames) {
                Release::Off => 0.0,
                Release::Native(step) => f64::from(self.read() - self.read().sqrt() * step * 0.045),
                Release::Elapsed(step) => self.level - self.level.sqrt() * step * 0.045,
            };
        }
        self.level = self.level.max(f64::from(activity));
        Ok(self.read())
    }

    /// Approximate the no-event envelope when no audio callbacks arrive.
    /// The continuous solution for sqrt(activity) is a linear decay.
    pub fn advance_idle(&mut self, elapsed: Duration) {
        if elapsed.is_zero() {
            return;
        }
        let fall = f64::from(self.falloff_tenths) / 10.0 * elapsed.as_secs_f64();
        let root = self.level.sqrt() - 0.0225 * fall;
        let level = root.max(0.0).powi(2);
        self.level = if self.falloff_tenths == 0 || level < 1.0 / 512.0 {
            0.0
        } else {
            level
        };
    }
}
