// SPDX-License-Identifier: GPL-3.0-or-later
//! Planar audio between a disk worker and a realtime playback consumer.
//!
//! Allocate both endpoints before playback, drop them off the realtime
//! thread. The owner gives both sides the same Pass on each locate or
//! playlist revision, then primes the disk side before rolling. No sleeping,
//! file access, final buffer release, or waiting on the consumer. One reader
//! per clock domain. A pass belongs to its original endpoint pair.
//! Drain complete periods after the worker stops. A permanent shortfall
//! on a retired pair returns Replaced. Stop retrying on that pair.

use rtrb::{Consumer, Producer, PushError, RingBuffer};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pass {
    stream: usize,
    generation: u64,
    start: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    InvalidPosition,
    InvalidBuffer,
    /// No complete aligned period yet. All output channels are silent.
    Starved,
    /// This pass is obsolete, belongs to another pair, or its peer
    /// has retired and can no longer satisfy the request. Any later
    /// pass already in the queue is preserved.
    Replaced,
    /// A backwards read needs a fresh pass, even within a cached page.
    Behind,
    /// Internal pool invariant violated. Abandon the pair off-thread.
    Pool,
}

struct Page {
    generation: u64,
    start: i64,
    audio: Box<[f32]>,
}

pub struct Worker {
    stream: usize,
    channels: usize,
    free: Consumer<Page>,
    filled: Producer<Page>,
    retry: Option<Page>,
    frames: usize,
    generation: u64,
    next: i64,
}

pub struct Playback {
    stream: usize,
    free: Producer<Page>,
    filled: Consumer<Page>,
    head: Option<Page>,
    channels: usize,
    frames: usize,
    depth: usize,
    generation: u64,
    next: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FillError<E> {
    Queue(Error),
    Source {
        channel: usize,
        start: i64,
        error: E,
    },
    Short {
        channel: usize,
        start: i64,
        received: usize,
    },
}

pub fn prepare(channels: usize, frames: usize, depth: usize) -> Result<(Worker, Playback), Error> {
    // Limit both callback work after a seek and the total size of the
    // resident pool. Validate each factor before multiplying on 32-bit.
    if !(1..=64).contains(&channels)
        || !(1..=65536).contains(&frames)
        || !(2..=512).contains(&depth)
        || channels * frames > (16 * 1024 * 1024) / depth
    {
        return Err(Error::InvalidBuffer);
    }
    // Never let a delayed locate from a retired stream arm its replacement.
    // Allocate the identity on the owner thread, before creating any pages.
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let stream = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| Error::Pool)?;
    let (mut free, empty) = RingBuffer::new(depth);
    let (ready, filled) = RingBuffer::new(depth);
    for _ in 0..depth {
        let page = Page {
            generation: 0,
            start: 0,
            audio: vec![0.; channels * frames].into_boxed_slice(),
        };
        free.push(page).map_err(|_| Error::Pool)?;
    }
    Ok((
        Worker {
            stream,
            channels,
            free: empty,
            filled: ready,
            retry: None,
            frames,
            generation: 0,
            next: 0,
        },
        Playback {
            stream,
            free,
            filled,
            head: None,
            channels,
            frames,
            depth,
            generation: 0,
            next: 0,
        },
    ))
}

impl Worker {
    pub fn channels(&self) -> usize {
        self.channels
    }
    pub fn page_frames(&self) -> usize {
        self.frames
    }
    /// Start a new transport pass. Use the returned ticket on the consumer
    /// even if old pages occupy the entire pool. A priming read can recycle
    /// those immediately; no blocking handshake or third queue is needed.
    pub fn locate(&mut self, start: i64) -> Result<Pass, Error> {
        if start < 0 || start.checked_add(self.frames as i64).is_none() {
            return Err(Error::InvalidPosition);
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(Error::InvalidPosition)?;
        self.next = start;
        Ok(Pass {
            stream: self.stream,
            generation: self.generation,
            start,
        })
    }

    /// The caller loads one full page per channel or reports failure.
    /// No part of a failed page is published. Retry at the same sample or
    /// locate. At the end of the session the caller supplies explicit silence.
    /// Returns false if all pages are already in flight. A retired
    /// playback endpoint is reported as Queue(Replaced).
    pub fn fill<E>(
        &mut self,
        mut load: impl FnMut(usize, i64, &mut [f32]) -> Result<usize, E>,
    ) -> Result<bool, FillError<E>> {
        let start = self.next;
        let next = start
            .checked_add(self.frames as i64)
            .filter(|_| self.generation != 0)
            .ok_or(FillError::Queue(Error::InvalidPosition))?;
        if self.filled.is_abandoned() {
            return Err(FillError::Queue(Error::Replaced));
        }
        // Keep ownership across user code, even when the owner catches
        // an unwind from a reader and starts a fresh pass on this worker.
        if self.retry.is_none() {
            self.retry = self.free.pop().ok();
        }
        let Some(page) = self.retry.as_mut() else {
            return Ok(false);
        };
        page.start = start;
        page.generation = self.generation;
        for (channel, out) in page.audio.chunks_exact_mut(self.frames).enumerate() {
            out.fill(0.);
            let error = match load(channel, start, out) {
                Ok(received) if received == self.frames => {
                    if self.filled.is_abandoned() {
                        return Err(FillError::Queue(Error::Replaced));
                    }
                    continue;
                }
                Ok(received) => FillError::Short {
                    channel,
                    start,
                    received,
                },
                Err(error) => FillError::Source {
                    channel,
                    start,
                    error,
                },
            };
            return Err(error);
        }
        let page = self.retry.take().ok_or(FillError::Queue(Error::Pool))?;
        if let Err(PushError::Full(page)) = self.filled.push(page) {
            self.retry = Some(page);
            return Err(FillError::Queue(Error::Pool));
        }
        self.next = next;
        Ok(true)
    }
}

impl Playback {
    // All pages start at pass.start + k * frames and must have a
    // representable exclusive end. The short suffix at i64::MAX cannot
    // ever be filled, even if a single requested timestamp fits there.
    fn addressable(&self, pass: Pass, sample: i64) -> bool {
        let frames = self.frames as i64;
        sample <= i64::MAX - frames || sample < i64::MAX - (i64::MAX - pass.start) % frames
    }

    fn shortage(&self) -> Error {
        if self.filled.is_abandoned() {
            // rtrb tests the peer count with a relaxed load. Synchronize
            // with its release and recheck in case it pushed its last page
            // between our failed pop/peek and the observation of exit.
            std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
            if self.filled.is_empty() {
                return Error::Replaced;
            }
        }
        Error::Starved
    }

    fn recycle(&mut self) -> Result<(), Error> {
        // The entire pool contains exactly depth pages. Since we own one
        // here, the return queue necessarily has a free slot. Keep ownership
        // even on an invariant violation; never drop a page on this thread.
        let page = self.head.take().ok_or(Error::Pool)?;
        if let Err(PushError::Full(page)) = self.free.push(page) {
            self.head = Some(page);
            return Err(Error::Pool);
        }
        Ok(())
    }

    /// Bounded discard after seek, rapid revisions or skipped periods.
    /// Can be called while stopped to free stale buffers for a new pass.
    pub fn prime(&mut self, pass: Pass, at: i64) -> Result<(), Error> {
        self.prime_period(pass, at, at)
    }

    fn prime_period(&mut self, pass: Pass, at: i64, last: i64) -> Result<(), Error> {
        if pass.stream != self.stream {
            return Err(Error::Replaced);
        }
        // Reject an impossible tail before consuming the old queue.
        if at < pass.start || !self.addressable(pass, last) {
            return Err(Error::InvalidPosition);
        }
        if self.generation > pass.generation {
            return Err(Error::Replaced);
        }
        if self.generation < pass.generation {
            self.next = pass.start;
            self.generation = pass.generation;
        }
        if at < self.next {
            return Err(Error::Behind);
        }
        for _ in 0..self.depth {
            if self.head.is_none() {
                self.head = self.filled.pop().ok();
            }
            let page = self.head.as_ref().ok_or_else(|| self.shortage())?;
            if page.generation > pass.generation {
                return Err(Error::Replaced);
            }
            if page.generation == pass.generation {
                if at < page.start {
                    return Err(Error::Behind);
                }
                if at < page.start + self.frames as i64 {
                    return Ok(());
                }
            }
            self.recycle()?;
        }
        Err(self.shortage())
    }

    /// Supply a complete period of 1..=page_frames in every channel. A
    /// miss produces silence on ALL channels. Timestamps never slide. A
    /// two-page request can be retried at the original position after fill.
    pub fn render(&mut self, pass: Pass, at: i64, out: &mut [&mut [f32]]) -> Result<(), Error> {
        let result = self.copy(pass, at, out);
        if result.is_err() {
            for channel in out {
                channel.fill(0.)
            }
        }
        result
    }

    fn copy(&mut self, pass: Pass, at: i64, out: &mut [&mut [f32]]) -> Result<(), Error> {
        let n = out.first().map_or(0, |p| p.len());
        if out.len() != self.channels
            || n == 0
            || n > self.frames
            || out.iter().any(|p| p.len() != n)
        {
            return Err(Error::InvalidBuffer);
        }
        let end = at.checked_add(n as i64).ok_or(Error::InvalidPosition)?;
        self.prime_period(pass, at, end - 1)?;
        let page = self.head.as_ref().ok_or(Error::Pool)?;
        let skip = (at - page.start) as usize;
        let first = n.min(self.frames - skip);
        let tail = if first < n {
            let next = match self.filled.peek() {
                Ok(next) if next.generation == pass.generation => next,
                Err(_) if self.shortage() == Error::Starved => return Err(Error::Starved),
                _ => {
                    // A shorter retry must not expose the retired tail.
                    // Give its slot back without consuming the newer page.
                    self.recycle()?;
                    return Err(Error::Replaced);
                }
            };
            if next.start != page.start + self.frames as i64 {
                return Err(Error::Pool);
            }
            Some(next)
        } else {
            None
        };
        for (i, dst) in out.iter_mut().enumerate() {
            let row = i * self.frames;
            dst[..first].copy_from_slice(&page.audio[row + skip..row + skip + first]);
            if let Some(next) = tail {
                dst[first..].copy_from_slice(&next.audio[row..row + n - first]);
            }
        }
        if skip + first == self.frames {
            self.recycle()?
        }
        self.next = end;
        Ok(())
    }
}
