// SPDX-License-Identifier: GPL-3.0-or-later
//! One opt-in mono Float32 capture and one monitor, driven by the caller.
//! No transport, devices, threads, network or format conversion. Prepare before
//! audio starts. Only capture, push, render, revoke and report are callback work.
#![forbid(unsafe_code)]

use std::io::{self, BufWriter, Write};
use std::num::{NonZeroU32, NonZeroU64};

pub const MAX_FRAMES: usize = 2048;
pub const MAX_PACKETS: usize = 64;

/// One locally authorized route. Rotate epoch when restarting or changing input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stream {
    pub project: u128,
    pub source: u128,
    pub listener: u128,
    pub epoch: u128,
    pub rate: NonZeroU32,
}

#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    pub stream: Stream,
    pub seq: u64,
    pub pcm: &'a [f32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Revoked,
    TimedOut,
    Exhausted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    BlockSize,
    Window,
    WrongStream,
    RateMismatch,
    StorageFull,
    NonFinite,
    Late,
    OutsideWindow,
    Conflict,
    Inactive(End),
}

impl Stream {
    fn validate(self, frames: usize) -> Result<(), Error> {
        if self.source == self.listener {
            return Err(Error::WrongStream);
        }
        if !(1..=MAX_FRAMES).contains(&frames) {
            return Err(Error::BlockSize);
        }
        Ok(())
    }

    /// Paired frame counts must cover the same elapsed interval on independent
    /// device clocks. Packet arrival jitter is not a clock measurement.
    pub fn clock_plan(self, local_rate: NonZeroU32, measured: Option<ClockSpan>) -> ClockPlan {
        let source = self.rate.get();
        let local = local_rate.get();
        let (input, output) = measured.map_or((u64::from(source), u64::from(local)), |span| {
            (span.source.get(), span.local.get())
        });
        if source == local && input == output {
            return ClockPlan::BitExact;
        }
        let nominal = i128::from(output) * i128::from(source);
        let delta = i128::from(input) * i128::from(local) - nominal;
        ClockPlan::ResampleMonitor {
            input_per_output: input as f64 / output as f64,
            skew_ppm: delta as f64 * 1_000_000.0 / nominal as f64,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ClockSpan {
    pub source: NonZeroU64,
    pub local: NonZeroU64,
}

/// A plan for a separate monitor converter. Never modify the take or the mix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClockPlan {
    BitExact,
    ResampleMonitor {
        input_per_output: f64,
        skew_ppm: f64,
    },
}

#[derive(Debug)]
pub enum Captured<'a> {
    Published(Packet<'a>),
    LocalOnly(End),
}

/// The recorder owns a fixed take buffer supplied by the local caller. Losing
/// the monitor path cannot block, truncate or replace any recorded period.
pub struct Capture<'a> {
    stream: Stream,
    frames: usize,
    next: Result<u64, End>,
    storage: &'a mut [f32],
    written: usize,
}

impl<'a> Capture<'a> {
    pub fn start(
        stream: Stream,
        frames: usize,
        first: u64,
        storage: &'a mut [f32],
    ) -> Result<Self, Error> {
        stream.validate(frames)?;
        if storage.len() < frames {
            return Err(Error::StorageFull);
        }
        Ok(Self {
            stream,
            frames,
            next: Ok(first),
            storage,
            written: 0,
        })
    }

    /// The packet borrows the input only. Push or copy it before reusing input.
    /// Full storage rejects the entire period, never wrapping over the original.
    pub fn capture<'b>(&mut self, pcm: &'b [f32]) -> Result<Captured<'b>, Error> {
        if pcm.len() != self.frames {
            return Err(Error::BlockSize);
        }
        let remaining = &mut self.storage[self.written..];
        let dest = remaining.get_mut(..self.frames).ok_or(Error::StorageFull)?;
        dest.copy_from_slice(pcm);
        self.written += self.frames;
        match self.next {
            Ok(seq) => {
                self.next = seq.checked_add(1).ok_or(End::Exhausted);
                Ok(Captured::Published(Packet {
                    stream: self.stream,
                    seq,
                    pcm,
                }))
            }
            Err(reason) => Ok(Captured::LocalOnly(reason)),
        }
    }

    pub fn revoke(&mut self) {
        if self.next.is_ok() {
            self.next = Err(End::Revoked);
        }
    }

    pub fn finish(self) -> Original<'a> {
        Original {
            rate: self.stream.rate,
            samples: &self.storage[..self.written],
        }
    }
}

/// Only a completed local capture yields an original. No monitor data or DSP.
pub struct Original<'a> {
    rate: NonZeroU32,
    samples: &'a [f32],
}

impl Original<'_> {
    pub fn rate(&self) -> NonZeroU32 {
        self.rate
    }

    pub fn samples(&self) -> &[f32] {
        self.samples
    }

    /// Off the audio thread. RIFF/WAVE mono IEEE Float32 with a fact chunk.
    /// Keep the original available for another destination if a write fails.
    pub fn write_wav(&self, out: impl Write) -> io::Result<()> {
        let too_large = || io::Error::new(io::ErrorKind::InvalidInput, "exceeds RIFF limits");
        let frames = u32::try_from(self.samples.len()).map_err(|_| too_large())?;
        let data = frames.checked_mul(4).ok_or_else(too_large)?;
        let riff = data.checked_add(50).ok_or_else(too_large)?;
        let bytes_sec = self.rate.get().checked_mul(4).ok_or_else(too_large)?;
        let mut w = BufWriter::new(out);
        w.write_all(b"RIFF")?;
        w.write_all(&riff.to_le_bytes())?;
        w.write_all(b"WAVEfmt ")?;
        w.write_all(&18u32.to_le_bytes())?;
        w.write_all(&3u16.to_le_bytes())?;
        w.write_all(&1u16.to_le_bytes())?;
        w.write_all(&self.rate.get().to_le_bytes())?;
        w.write_all(&bytes_sec.to_le_bytes())?;
        w.write_all(&4u16.to_le_bytes())?;
        w.write_all(&32u16.to_le_bytes())?;
        w.write_all(&0u16.to_le_bytes())?;
        w.write_all(b"fact")?;
        w.write_all(&4u32.to_le_bytes())?;
        w.write_all(&frames.to_le_bytes())?;
        w.write_all(b"data")?;
        w.write_all(&data.to_le_bytes())?;
        for sample in self.samples {
            w.write_all(&sample.to_le_bytes())?;
        }
        w.flush()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Buffering {
    pub frames: usize,
    pub window: usize,
    pub delay: usize,
    pub timeout: NonZeroU32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arrival {
    Accepted,
    Duplicate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Playout {
    Priming,
    Audio(u64),
    Gap(u64),
    Timeout(u64),
}

/// Counts are packets. A late arrival is not counted as another missed period.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Report {
    pub accepted: u64,
    pub reordered: u64,
    pub duplicates: u64,
    pub conflicts: u64,
    pub late: u64,
    pub outside: u64,
    pub invalid: u64,
    pub played: u64,
    pub lost: u64,
    pub longest_gap: u64,
    pub buffered: u32,
    pub discarded_on_revoke: u32,
    pub end: Option<End>,
}

fn count(value: &mut u64) {
    *value = value.saturating_add(1);
}

/// Single owner, one expected sequence number per playback period, including
/// gaps. No waiting for retransmission. Create a fresh subscription to restart.
pub struct RemoteInput {
    stream: Stream,
    config: Buffering,
    next: u64,
    highest: Option<u64>,
    samples: Box<[f32]>,
    occupied: u64,
    missing: u64,
    report: Report,
}

impl RemoteInput {
    pub fn subscribe(
        stream: Stream,
        local_rate: NonZeroU32,
        first: u64,
        config: Buffering,
    ) -> Result<Self, Error> {
        stream.validate(config.frames)?;
        if stream.rate != local_rate {
            return Err(Error::RateMismatch);
        }
        if !(1..=MAX_PACKETS).contains(&config.window) || config.delay >= config.window {
            return Err(Error::Window);
        }
        Ok(Self {
            stream,
            config,
            next: first,
            highest: None,
            samples: vec![0.0; config.window * config.frames].into_boxed_slice(),
            occupied: 0,
            missing: 0,
            report: Report::default(),
        })
    }

    pub fn report(&self) -> Report {
        Report {
            buffered: self.occupied.count_ones(),
            ..self.report
        }
    }

    pub fn revoke(&mut self) {
        if self.report.end.is_none() {
            self.report.end = Some(End::Revoked);
            self.report.discarded_on_revoke = self.occupied.count_ones();
            self.occupied = 0;
        }
    }

    /// Only numbers in [next, next + window) can own slots. The checked
    /// difference also works at the final sequence number, without wrapping.
    pub fn push(&mut self, packet: Packet<'_>) -> Result<Arrival, Error> {
        if let Some(reason) = self.report.end {
            return Err(Error::Inactive(reason));
        }
        if packet.stream != self.stream {
            count(&mut self.report.invalid);
            return Err(Error::WrongStream);
        }
        if packet.seq < self.next {
            count(&mut self.report.late);
            return Err(Error::Late);
        }
        if packet.seq - self.next >= self.config.window as u64 {
            count(&mut self.report.outside);
            return Err(Error::OutsideWindow);
        }
        let frames = self.config.frames;
        if packet.pcm.len() != frames {
            count(&mut self.report.invalid);
            return Err(Error::BlockSize);
        }
        if packet.pcm.iter().any(|s| !s.is_finite()) {
            count(&mut self.report.invalid);
            return Err(Error::NonFinite);
        }
        let index = (packet.seq % self.config.window as u64) as usize;
        let bit = 1u64 << index;
        let slot = &mut self.samples[index * frames..][..frames];
        if self.occupied & bit != 0 {
            if slot
                .iter()
                .zip(packet.pcm)
                .all(|(a, b)| a.to_bits() == b.to_bits())
            {
                count(&mut self.report.duplicates);
                return Ok(Arrival::Duplicate);
            }
            count(&mut self.report.conflicts);
            return Err(Error::Conflict);
        }
        slot.copy_from_slice(packet.pcm);
        self.occupied |= bit;
        count(&mut self.report.accepted);
        if self.highest.is_some_and(|seq| packet.seq < seq) {
            count(&mut self.report.reordered);
        } else {
            self.highest = Some(packet.seq);
        }
        Ok(Arrival::Accepted)
    }

    /// Call once per local period. On every error, gap or startup delay the
    /// entire output is silent. The local recording never passes through here.
    pub fn render(&mut self, out: &mut [f32]) -> Result<Playout, Error> {
        out.fill(0.0);
        if let Some(reason) = self.report.end {
            return Err(Error::Inactive(reason));
        }
        let frames = self.config.frames;
        if out.len() != frames {
            return Err(Error::BlockSize);
        }
        if self.config.delay > 0 {
            self.config.delay -= 1;
            return Ok(Playout::Priming);
        }
        let seq = self.next;
        let index = (seq % self.config.window as u64) as usize;
        let bit = 1u64 << index;
        let result = if self.occupied & bit != 0 {
            out.copy_from_slice(&self.samples[index * frames..][..frames]);
            self.occupied &= !bit;
            self.missing = 0;
            count(&mut self.report.played);
            Playout::Audio(seq)
        } else {
            count(&mut self.report.lost);
            count(&mut self.missing);
            self.report.longest_gap = self.report.longest_gap.max(self.missing);
            if self.missing >= u64::from(self.config.timeout.get()) && self.occupied == 0 {
                self.report.end = Some(End::TimedOut);
                return Ok(Playout::Timeout(seq));
            }
            Playout::Gap(seq)
        };
        match seq.checked_add(1) {
            Some(next) => self.next = next,
            None => self.report.end = Some(End::Exhausted),
        }
        Ok(result)
    }
}
