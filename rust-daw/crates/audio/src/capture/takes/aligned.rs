// SPDX-License-Identifier: GPL-3.0-or-later
//! Finite, forward, unity-speed audio punch. All channels share a clock
//! and latency. This adapter does not control transport or measure latency.
use super::{Config, Input, InputError, Punch, Recorder, input::Block, start_bound};
use std::{
    io::{self, ErrorKind},
    ops::Range,
    path::Path,
};

/// Route::process_output_buffers advances the writer's clock by playback.
/// No processor upstream of the writer may add delay in this model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Alignment {
    /// DiskWriter shifts both bounds by capture + playback. In raw
    /// transport frames only the input latency remains.
    ExistingMaterial { capture: u32, playback: u32 },
    /// The writer keeps both bounds on the session timeline. On the raw
    /// transport clock they are earlier by playback frames.
    CaptureTime { playback: u32 },
}

impl Alignment {
    fn playback(self) -> i64 {
        match self {
            Self::ExistingMaterial { playback, .. } | Self::CaptureTime { playback } => {
                i64::from(playback)
            }
        }
    }

    fn selection(self, session: &Range<i64>) -> Option<Range<i64>> {
        let p = self.playback();
        let offset = match self {
            Self::ExistingMaterial { capture, .. } => {
                // A finite tail requires capture to have started before
                // punch-out. Otherwise the result depends on block splitting.
                if i64::from(capture) >= session.end - session.start {
                    return None;
                }
                i64::from(capture) + p
            }
            Self::CaptureTime { .. } => 0,
        };
        // Require both clocks to be representable, including the exclusive end.
        let first = session.start.checked_add(offset)?;
        let last = session.end.checked_add(offset)?;
        Some(first - p..last - p)
    }
}

/// Result of reporting a revised input latency between blocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LatencyUpdate {
    Unchanged,
    Applied,
    /// Capture began, one of the proposed boundaries has passed, or the
    /// current alignment ignores input latency.
    Frozen,
    /// The proposed interval is unrepresentable or would start too late.
    OutOfRange,
}

/// Prepare one non-looping, two-sided punch. Config::start is the raw
/// transport frame of the first supplied block (pre-roll). Config::end
/// must contain the exclusive punch-out on the session timeline. Input
/// latency must be shorter than the window for ExistingMaterial. Supply
/// enough pre-roll to reach the earlier raw start for CaptureTime.
///
/// Keep feeding blocks until remaining() reaches zero. Do not request
/// Stop at punch-out while a delayed input tail is pending. A premature
/// finish fails and offers a verified prefix instead of publishing a take.
/// The returned recorder and its counters cover only the selected session
/// frames. Its Config::start and BWF position are both punch_in.
pub fn start_aligned(
    path: impl AsRef<Path>,
    config: Config,
    punch_in: i64,
    alignment: Alignment,
) -> io::Result<(Recorder, AlignedInput)> {
    start_aligned_with(path.as_ref(), config, punch_in, alignment, None)
}

pub(super) fn start_aligned_with(
    path: &Path,
    config: Config,
    punch_in: i64,
    alignment: Alignment,
    binding: Option<blake3::Hash>,
) -> io::Result<(Recorder, AlignedInput)> {
    config.validate()?;
    let end = config.end.ok_or(ErrorKind::InvalidInput)?;
    let session = punch_in..end;
    if session.is_empty() || punch_in < config.start {
        return Err(ErrorKind::InvalidInput.into());
    }
    let raw = alignment
        .selection(&session)
        .filter(|range| range.start >= config.start)
        .ok_or(ErrorKind::InvalidInput)?;
    let (recorder, input) = start_bound(
        path,
        Config {
            start: punch_in,
            ..config
        },
        Punch {
            start: punch_in,
            end: Some(end),
            repeat_every: None,
        },
        binding,
    )?;
    Ok((
        recorder,
        AlignedInput {
            input,
            session,
            raw,
            alignment,
            next: config.start,
            rate: config.rate,
        },
    ))
}

/// Single-producer adapter. Supply uncorrected transport positions and
/// original buffers. No slicing, additional guide trim or per-channel delay.
pub struct AlignedInput {
    input: Input,
    session: Range<i64>,
    raw: Range<i64>,
    alignment: Alignment,
    next: i64,
    rate: u32,
}

impl AlignedInput {
    #[cfg(target_os = "linux")]
    pub(super) fn driver_state(&self) -> (Config, std::sync::Arc<super::Shared>) {
        self.input.driver_state()
    }

    pub(super) fn select_ports(&mut self, width: u16, order: &[u16]) {
        self.input.select_ports(width, order);
    }

    /// Absolute raw position expected for the next block.
    pub fn next_frame(&self) -> i64 {
        self.next
    }

    /// Frames to consume on the transport clock, including pre-roll.
    pub fn remaining(&self) -> u64 {
        (self.raw.end - self.next) as u64
    }

    pub fn free_frames(&self) -> usize {
        self.input.free_frames()
    }

    /// Half-open selection on the raw transport clock.
    pub fn input_range(&self) -> Range<i64> {
        self.raw.clone()
    }

    /// Same selection on the clock passed from Route to DiskWriter.
    pub fn writer_range(&self) -> Range<i64> {
        let p = self.alignment.playback();
        self.raw.start + p..self.raw.end + p
    }

    /// Positive remaining tail at or after punch-out for one uninterrupted
    /// ExistingMaterial input. Only report an active, started capture with
    /// at most 100 ms left. This is not permission to roll a live transport:
    /// session events, sync and other armed routes require separate checks.
    pub fn pending_tail(&self) -> Option<u32> {
        let left = self.remaining();
        (matches!(self.alignment, Alignment::ExistingMaterial { .. })
            && !self.input.stopped()
            && self.next >= self.session.end
            && self.next > self.raw.start
            && left > 0
            && left <= u64::from(self.rate / 10))
        .then_some(left as u32)
    }

    /// Only revise input latency while both old and new starts are
    /// reachable. Playback offset, session position and duration stay fixed.
    pub fn update_capture(&mut self, frames: u32) -> LatencyUpdate {
        let Alignment::ExistingMaterial { capture, playback } = self.alignment else {
            return LatencyUpdate::Frozen;
        };
        if capture == frames {
            return LatencyUpdate::Unchanged;
        }
        if self.input.stopped() || self.next > self.raw.start {
            return LatencyUpdate::Frozen;
        }
        let next = Alignment::ExistingMaterial {
            capture: frames,
            playback,
        };
        let Some(window) = next.selection(&self.session) else {
            return LatencyUpdate::OutOfRange;
        };
        if self.next > window.start {
            return LatencyUpdate::Frozen;
        }
        self.raw = window;
        self.alignment = next;
        LatencyUpdate::Applied
    }

    pub fn xrun(&mut self, missing: usize) -> Result<(), InputError> {
        self.input.xrun(missing)
    }

    /// Returns accepted frames, not the number of input frames consumed.
    pub fn push_planar(&mut self, at: i64, planes: &[&[f32]]) -> Result<usize, InputError> {
        self.push(at, Block::Planar(planes))
    }

    /// The first frame in the slice is at raw transport position `at`.
    pub fn push_interleaved(&mut self, at: i64, samples: &[f32]) -> Result<usize, InputError> {
        self.push(at, Block::Interleaved(samples))
    }

    fn push(&mut self, at: i64, block: Block<'_>) -> Result<usize, InputError> {
        // Loss positions in Recorder are on the session clock. Express any
        // raw discontinuity relative to the next expected aligned frame.
        let position = self.input.next_frame();
        let observed = position.saturating_add(at.saturating_sub(self.next));
        let n = self.input.enter_block(observed, &block)?;
        if at != self.next {
            return Err(self.input.reject(InputError::Discontinuity, observed, n));
        }
        let consumed = (self.raw.end - at).min(n as i64);
        let skip = (self.raw.start - at).clamp(0, consumed);
        let count = (consumed - skip) as usize;
        if count == 0 {
            self.input.skip();
        } else {
            self.input.push(position, count, block, skip as usize)?;
        }
        self.next += consumed;
        Ok(count)
    }
}
