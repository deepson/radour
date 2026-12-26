// SPDX-License-Identifier: GPL-3.0-or-later
//! One opt-in remote mono monitor. Packet time belongs to the source, render
//! time to the listener. Only the monitor converts between clocks.
#![forbid(unsafe_code)]

use crate::remote_input::{
    Arrival, Buffering, ClockPlan, ClockSpan, End, Error, MAX_FRAMES, MAX_PACKETS, Packet, Playout,
    RemoteInput, Report, Stream,
};
use std::num::NonZeroU32;

pub mod adaptive;
#[cfg(unix)]
pub mod pipe;

/// Measured counts must cover the same interval on the two devices. Never
/// estimate skew from arrival times. Recalibrate on a new stream epoch.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    stream: Stream,
    local_rate: NonZeroU32,
    buffering: Buffering,
    source: u64,
    local: u64,
    clock: ClockPlan,
}

impl Plan {
    pub fn new(
        stream: Stream,
        local_rate: NonZeroU32,
        measured: Option<ClockSpan>,
        buffering: Buffering,
    ) -> Result<Self, Error> {
        if stream.source == stream.listener {
            return Err(Error::WrongStream);
        }
        if !(1..=MAX_FRAMES).contains(&buffering.frames) {
            return Err(Error::BlockSize);
        }
        if !(1..=MAX_PACKETS).contains(&buffering.window) || buffering.delay >= buffering.window {
            return Err(Error::Window);
        }
        let clock = stream.clock_plan(local_rate, measured);
        let (source, local) = measured.map_or(
            (u64::from(stream.rate.get()), u64::from(local_rate.get())),
            |span| (span.source.get(), span.local.get()),
        );
        // Bound callback work and reject implausible clock observations.
        if source > local.saturating_mul(2)
            || local > source.saturating_mul(2)
            || matches!(clock, ClockPlan::ResampleMonitor { skew_ppm, .. } if skew_ppm.abs() > 5_000.0)
        {
            return Err(Error::RateMismatch);
        }
        Ok(Self {
            stream,
            local_rate,
            buffering,
            source,
            local,
            clock,
        })
    }

    pub fn clock(&self) -> ClockPlan {
        self.clock
    }

    /// Convert a capture timestamp to the first local frame at or after it.
    pub fn local_frame(&self, source_frame: u64) -> Option<u64> {
        (u128::from(source_frame) * u128::from(self.local))
            .div_ceil(u128::from(self.source))
            .try_into()
            .ok()
    }

    /// First source frame to first output frame, including packet collection,
    /// extra jitter reserve and one frame of lookahead for interpolation.
    pub fn latency_frames(&self) -> u64 {
        let b = self.buffering;
        let frames = (b.delay + 1) * b.frames + usize::from(self.source != self.local);
        self.local_frame(frames as u64).expect("bounded plan")
    }

    /// Preallocated Float32 slots for the jitter ring plus one decoding block.
    /// Two scalar interpolation points are stored inline.
    pub fn pcm_slots(&self) -> usize {
        (self.buffering.window + 1) * self.buffering.frames
    }
}

/// No monitor, IPC, clock processing or gain stage needed for a local route.
pub fn bypass(local: &[f32], out: &mut [f32]) -> Result<(), Error> {
    if local.len() != out.len() || !(1..=MAX_FRAMES).contains(&local.len()) {
        out.fill(0.0);
        return Err(Error::BlockSize);
    }
    out.copy_from_slice(local);
    Ok(())
}

/// Cumulative per epoch. Depth excludes the block being rendered. A gap
/// counts once on the source timeline even if a late copy subsequently arrives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Feedback {
    pub latency_frames: u64,
    pub local_frames: u64,
    pub silent_frames: u64,
    pub buffered: u32,
    pub peak_buffered: u32,
    pub played: u64,
    pub lost: u64,
    pub last_gap: Option<u64>,
    pub late: u64,
    pub end: Option<End>,
}

/// Single callback owner. Allocate and drop off-thread. The local take stays
/// with remote_input::Capture and never passes through this renderer.
pub struct Monitor {
    plan: Plan,
    queue: RemoteInput,
    block: Box<[f32]>,
    index: usize,
    valid: bool,
    remaining_delay: u64,
    // Source position is advanced as an exact rational, never per-block rounded.
    phase: u64,
    advance: u8,
    left: Option<f32>,
    right: Option<Option<f32>>,
    feedback: Feedback,
}

impl Monitor {
    pub fn new(plan: Plan) -> Result<Self, Error> {
        let frames = plan.buffering.frames;
        // The ring is clocked in source packets. Delay is applied in local frames.
        let queue = RemoteInput::subscribe(
            plan.stream,
            plan.stream.rate,
            0,
            Buffering {
                delay: 0,
                ..plan.buffering
            },
        )?;
        let latency_frames = plan.latency_frames();
        Ok(Self {
            plan,
            queue,
            block: vec![0.0; frames].into_boxed_slice(),
            index: frames,
            valid: false,
            remaining_delay: latency_frames,
            phase: 0,
            advance: 1,
            left: None,
            right: None,
            feedback: Feedback {
                latency_frames,
                ..Feedback::default()
            },
        })
    }

    pub fn push(&mut self, packet: Packet<'_>) -> Result<Arrival, Error> {
        let arrival = self.queue.push(packet)?;
        self.feedback.peak_buffered = self
            .feedback
            .peak_buffered
            .max(self.queue.report().buffered);
        Ok(arrival)
    }

    pub fn report(&self) -> Report {
        self.queue.report()
    }

    pub fn feedback(&self) -> Feedback {
        let r = self.report();
        Feedback {
            buffered: r.buffered,
            played: r.played,
            lost: r.lost,
            late: r.late,
            end: r.end,
            ..self.feedback
        }
    }

    pub fn revoke(&mut self) {
        self.queue.revoke();
        self.feedback.end = self.queue.report().end;
        self.index = self.block.len();
        self.left = None;
        self.right = None;
    }

    // None is a missing sample. Do not interpolate across a hole.
    fn pull(&mut self) -> Option<f32> {
        if self.index == self.block.len() {
            self.valid = match self.queue.render(&mut self.block) {
                Ok(Playout::Audio(_)) => true,
                Ok(Playout::Gap(seq) | Playout::Timeout(seq)) => {
                    self.feedback.last_gap = Some(seq);
                    false
                }
                _ => return None,
            };
            self.feedback.end = self.queue.report().end;
            self.index = 0;
        }
        let sample = self.valid.then_some(self.block[self.index]);
        self.index += 1;
        sample
    }

    fn sample(&mut self, source: u64, local: u64) -> Option<f32> {
        for _ in 0..self.advance {
            self.left = self.right.take().unwrap_or_else(|| self.pull());
        }
        let sample = if self.phase == 0 {
            self.left
        } else {
            // An empty lookahead and a cached hole are different states.
            if self.right.is_none() {
                self.right = Some(self.pull());
            }
            self.left.zip(self.right.flatten()).map(|(a, b)| {
                let t = self.phase as f64 / local as f64;
                (f64::from(a) * (1.0 - t) + f64::from(b) * t) as f32
            })
        };
        // The plan bounds the ratio to [1/2, 2]. Two comparisons
        // suffice, including for counters close to u64::MAX.
        let mut next = u128::from(self.phase) + u128::from(source);
        let period = u128::from(local);
        self.advance = 0;
        for _ in 0..2 {
            if next >= period {
                next -= period;
                self.advance += 1;
            }
        }
        self.phase = next as u64;
        sample
    }

    /// Fill a local period. Packet and period sizes are independent. Silence
    /// after startup (gaps or terminal mute) is counted in listener frames.
    pub fn render(&mut self, out: &mut [f32]) -> Result<Feedback, Error> {
        self.render_at(out, self.plan.source, self.plan.local)
    }

    // The denominator stays fixed throughout a stream, including when
    // adaptive playback crosses unity with a fractional sample in flight.
    fn render_at(&mut self, out: &mut [f32], source: u64, local: u64) -> Result<Feedback, Error> {
        out.fill(0.0);
        if !(1..=MAX_FRAMES).contains(&out.len()) {
            return Err(Error::BlockSize);
        }
        self.feedback.local_frames = self.feedback.local_frames.saturating_add(out.len() as u64);
        let wait = self.remaining_delay.min(out.len() as u64);
        self.remaining_delay -= wait;
        let direct =
            source == local && self.phase == 0 && self.advance == 1 && self.right.is_none();
        for value in &mut out[wait as usize..] {
            let sample = if self.feedback.end.is_some() {
                None
            } else if direct {
                self.pull()
            } else {
                self.sample(source, local)
            };
            if let Some(v) = sample {
                *value = v;
            } else {
                self.feedback.silent_frames = self.feedback.silent_frames.saturating_add(1);
            }
        }
        Ok(self.feedback())
    }
}
