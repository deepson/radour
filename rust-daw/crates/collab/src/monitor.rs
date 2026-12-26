// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{MicInput, Project};
use alloc::{vec, vec::Vec};

/// One mono block at the project rate. Block numbers increase by one per
/// period, including periods dropped in transit. Rotate the stream on restart.
#[derive(Clone, Copy, Debug)]
pub struct MicBlock<'a> {
    pub project: Project,
    pub input: MicInput,
    pub number: u64,
    pub samples: &'a [f32],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MonitorError {
    Inactive,
    WrongProject,
    WrongInput,
    BlockSize,
    Delay,
    NonFinite,
    Late,
    OutsideWindow,
    ConflictingBlock,
    Exhausted,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arrival {
    Buffered,
    Duplicate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Playout {
    Priming,
    Audio(u64),
    Gap(u64),
}

const WINDOW: usize = 32;
const MAX_FRAMES: usize = 2048;

pub(crate) struct Monitor {
    frames: usize,
    delay: usize,
    next: Option<u64>,
    occupied: [bool; WINDOW],
    samples: Vec<f32>,
}

impl Monitor {
    pub fn new(first: u64, frames: usize, delay: usize) -> Result<Self, MonitorError> {
        if !(1..=MAX_FRAMES).contains(&frames) {
            return Err(MonitorError::BlockSize);
        }
        if delay >= WINDOW {
            return Err(MonitorError::Delay);
        }
        Ok(Self {
            frames,
            delay,
            next: Some(first),
            occupied: [false; WINDOW],
            samples: vec![0.0; frames * WINDOW],
        })
    }

    pub fn push(&mut self, number: u64, data: &[f32]) -> Result<Arrival, MonitorError> {
        let next = self.next.ok_or(MonitorError::Exhausted)?;
        let offset = number.checked_sub(next).ok_or(MonitorError::Late)?;
        if offset >= WINDOW as u64 {
            return Err(MonitorError::OutsideWindow);
        }
        if data.len() != self.frames {
            return Err(MonitorError::BlockSize);
        }
        if !data.iter().all(|s| s.is_finite()) {
            return Err(MonitorError::NonFinite);
        }

        // Within [next, next + WINDOW) each number has a unique slot.
        // Consume or expire it before admitting the next turn of the ring.
        let slot = (number % WINDOW as u64) as usize;
        let start = slot * self.frames;
        let dest = &mut self.samples[start..start + self.frames];
        if self.occupied[slot] {
            return if dest
                .iter()
                .zip(data)
                .all(|(a, b)| a.to_bits() == b.to_bits())
            {
                Ok(Arrival::Duplicate)
            } else {
                Err(MonitorError::ConflictingBlock)
            };
        }
        dest.copy_from_slice(data);
        self.occupied[slot] = true;
        Ok(Arrival::Buffered)
    }

    /// The caller has cleared the output. A missed deadline consumes exactly
    /// one period so a lost packet cannot stall or shift the following audio.
    pub fn read(&mut self, out: &mut [f32]) -> Result<Playout, MonitorError> {
        if out.len() != self.frames {
            return Err(MonitorError::BlockSize);
        }
        if self.delay > 0 {
            self.delay -= 1;
            return Ok(Playout::Priming);
        }
        let number = self.next.ok_or(MonitorError::Exhausted)?;
        self.next = number.checked_add(1);
        let slot = (number % WINDOW as u64) as usize;
        if !self.occupied[slot] {
            return Ok(Playout::Gap(number));
        }
        self.occupied[slot] = false;
        let start = slot * self.frames;
        out.copy_from_slice(&self.samples[start..start + self.frames]);
        Ok(Playout::Audio(number))
    }
}
