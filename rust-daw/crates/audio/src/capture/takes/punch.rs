// SPDX-License-Identifier: GPL-3.0-or-later
//! One monotonic, already latency-compensated input clock. Files pack
//! only selected samples. Repeated passes share the same playlist range.
use super::{Config, disk, journal};
use std::{
    io::{self, ErrorKind},
    ops::Range,
    path::Path,
};

/// Half-open recording window in session frames. The first callback starts
/// at Config::start, at or before punch-in. A repeating window requires
/// both edges. A period longer than the window skips the gap on every lap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Punch {
    pub start: i64,
    pub end: Option<i64>,
    pub repeat_every: Option<i64>,
}

/// One nonempty playlist region. All ranges are half-open in frames.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pass {
    /// Zero-based chronological layer.
    pub index: u64,
    /// Offsets in the interleaved file, contiguous across all passes.
    pub source: Range<u64>,
    /// Absolute positions on the unrolled input clock.
    pub input: Range<i64>,
    /// Positions in the session after folding the loop.
    pub timeline: Range<i64>,
    /// The take ended before the requested right edge of this pass.
    pub partial: bool,
}

/// Compact pass table. Indexing and storage stay constant even for
/// one-frame loops. Iteration is an offline operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassTable {
    punch: Punch,
    frames: u64,
}

impl PassTable {
    /// Reopen a finalized Radour punched take. Checks the file geometry,
    /// schedule and full payload checksum. No arbitrary WAV inference.
    pub fn read(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut file = disk::open_source(path.as_ref())?;
        let (plan, frames, _) = journal::read(&mut file, true)?;
        Ok(plan.table(frames))
    }

    pub fn punch(self) -> Punch {
        self.punch
    }
    pub fn frames(self) -> u64 {
        self.frames
    }
    pub fn is_empty(self) -> bool {
        self.frames == 0
    }

    pub fn len(self) -> u64 {
        match self.punch.width() {
            Some(width) => self.frames.div_ceil(width),
            None => u64::from(!self.is_empty()),
        }
    }

    pub fn get(self, index: u64) -> Option<Pass> {
        if index >= self.len() {
            return None;
        }
        let width = self.punch.width().unwrap_or(self.frames);
        let source = index * width;
        let len = width.min(self.frames - source);
        let input = self.punch.position(source);
        let at = self.punch.start;
        Some(Pass {
            index,
            source: source..source + len,
            input: input..input + len as i64,
            timeline: at..at + len as i64,
            partial: len < width,
        })
    }

    pub fn iter(self) -> impl DoubleEndedIterator<Item = Pass> {
        (0..self.len()).map(move |index| self.get(index).unwrap())
    }
}

impl Punch {
    fn width(self) -> Option<u64> {
        self.end.map(|end| (end - self.start) as u64)
    }

    /// Rank in the packed file. No loop or callback-size-dependent work.
    pub(super) fn before(self, at: i64) -> u64 {
        if at <= self.start {
            return 0;
        }
        let elapsed = (at - self.start) as u64;
        match (self.width(), self.repeat_every) {
            (Some(width), Some(period)) => {
                let period = period as u64;
                elapsed / period * width + (elapsed % period).min(width)
            }
            (Some(width), None) => elapsed.min(width),
            _ => elapsed,
        }
    }

    /// Inverse rank of an existing sample. Validation bounds width by
    /// period and all offsets by before(i64::MAX).
    pub(super) fn position(self, offset: u64) -> i64 {
        match (self.width(), self.repeat_every) {
            (Some(width), Some(period)) => {
                self.start + (offset / width) as i64 * period + (offset % width) as i64
            }
            _ => self.start + offset as i64,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Plan {
    pub config: Config,
    pub punch: Punch,
    pub stop: Option<i64>,
    pub journal: bool,
    /// Optional binding of group channels to plan.json, covered by both receipts.
    pub group: Option<blake3::Hash>,
}

impl Plan {
    pub fn new(config: Config, window: Option<Punch>) -> io::Result<Self> {
        config.validate()?;
        let punch = window.unwrap_or(Punch {
            start: config.start,
            end: None,
            repeat_every: None,
        });
        if punch.start < config.start
            || punch.start == i64::MAX
            || config.end.is_some_and(|end| end <= punch.start)
            || punch.end.is_some_and(|end| end <= punch.start)
            || punch
                .repeat_every
                .is_some_and(|period| punch.end.is_none_or(|end| period < end - punch.start))
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let stop = match (punch.repeat_every, punch.end) {
            (None, Some(out)) => Some(config.end.map_or(out, |end| end.min(out))),
            _ => config.end,
        };
        Ok(Self {
            config,
            punch,
            stop,
            journal: window.is_some(),
            group: None,
        })
    }

    pub fn table(self, frames: u64) -> PassTable {
        PassTable {
            punch: self.punch,
            frames,
        }
    }

    pub fn prefix_end(self, frames: u64) -> i64 {
        if frames == 0 {
            self.config.start
        } else {
            self.punch.position(frames - 1) + 1
        }
    }
}
