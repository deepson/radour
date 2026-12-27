// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Config, InputError, Loss, Plan, Progress};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{
        AtomicBool, AtomicI64, AtomicU8, AtomicU64, AtomicUsize,
        Ordering::{AcqRel, Acquire, Relaxed, Release},
    },
};

// One producer, one disk worker. Stop closes admission but cannot revoke
// the producer's one in-flight reservation. Only the producer clears BUSY.
const BUSY: u8 = 1;
const STOP: u8 = 2;

#[derive(Default)]
pub(super) struct Shared {
    gate: AtomicU8,
    received: AtomicU64,
    accepted: AtomicU64,
    pub written: AtomicU64,
    high_water: AtomicUsize,
    pub io_failed: AtomicBool,
    fault: AtomicU8,
    driver_fault: AtomicU8,
    observed: AtomicI64,
    rejected: AtomicUsize,
}

impl Shared {
    pub fn stop(&self) {
        self.gate.fetch_or(STOP, AcqRel);
    }

    pub fn closed(&self) -> bool {
        self.gate.load(Acquire) == STOP
    }

    /// A backend notification can race the audio callback. Only close
    /// admission here. The callback owns its in-flight block and diagnostics.
    #[cfg(target_os = "linux")]
    pub fn driver_failure(&self, cause: InputError) {
        // A Stop requested during a callback still accepts that block.
        // Keep driver faults until the producer has actually gone idle.
        if self.gate.fetch_or(STOP, AcqRel) != STOP {
            let _ = self
                .driver_fault
                .compare_exchange(0, cause as u8, Release, Relaxed);
        }
    }

    pub fn progress(&self, config: Config) -> Progress {
        let gate = self.gate.load(Acquire);
        let driver = self.driver_fault.load(Acquire);
        let code = if driver == 0 {
            self.fault.load(Acquire)
        } else {
            driver
        };
        let cause = match code {
            x if x == InputError::Shape as u8 => Some(InputError::Shape),
            x if x == InputError::Sample as u8 => Some(InputError::Sample),
            x if x == InputError::Overrun as u8 => Some(InputError::Overrun),
            x if x == InputError::Discontinuity as u8 => Some(InputError::Discontinuity),
            x if x == InputError::Xrun as u8 => Some(InputError::Xrun),
            x if x == InputError::Disconnected as u8 => Some(InputError::Disconnected),
            x if x == InputError::ClockChanged as u8 => Some(InputError::ClockChanged),
            x if x == InputError::Stalled as u8 => Some(InputError::Stalled),
            _ => None,
        };
        let written = self.written.load(Acquire);
        let accepted = self.accepted.load(Acquire);
        let received = self.received.load(Acquire);
        Progress {
            received,
            accepted,
            written,
            high_water: self.high_water.load(Relaxed),
            stopping: gate & STOP != 0,
            io_failed: self.io_failed.load(Acquire),
            loss: cause.map(|cause| Loss {
                cause,
                expected: config.start + received as i64,
                observed: if driver == 0 {
                    self.observed.load(Relaxed)
                } else {
                    config.start + received as i64
                },
                frames: if driver == 0 {
                    self.rejected.load(Relaxed)
                } else {
                    0
                },
            }),
        }
    }
}

pub(super) type Sample = [u8; 4];

// A plain, validated interleaved buffer already has file order. The exact
// slice iterator cannot terminate early. rtrb commits the entire reservation
// without writing a default value into each slot first or exposing unsafe
// code here. Production uses the identity conversion for Sample.
fn enqueue_direct<T: From<Sample>>(queue: &mut Producer<T>, pcm: &[f32]) {
    let chunk = queue.write_chunk_uninit(pcm.len()).unwrap();
    let filled = chunk.fill_from_iter(pcm.iter().map(|x| T::from(x.to_le_bytes())));
    debug_assert_eq!(filled, pcm.len());
}

/// Move to one audio thread. Only push_* and xrun belong in the callback.
/// Release the endpoint off the audio thread, after requesting Stop.
pub struct Input {
    plan: Plan,
    queue: Producer<Sample>,
    shared: Arc<Shared>,
    next: i64,
    physical_width: usize,
    direct: bool,
    ports: [u16; 64],
}

pub(super) enum Block<'a> {
    Planar(&'a [&'a [f32]]),
    Interleaved(&'a [f32]),
}

impl Input {
    pub(super) fn prepare(plan: Plan, shared: Arc<Shared>) -> (Self, Consumer<Sample>) {
        let config = plan.config;
        let slots = config.queue_frames * usize::from(config.channels);
        let (mut queue, mut consumer) = RingBuffer::new(slots);
        // Touch every slot before handing the queue to the audio thread.
        queue.write_chunk(slots).unwrap().commit_all();
        consumer.read_chunk(slots).unwrap().commit_all();
        (
            Self {
                plan,
                queue,
                shared,
                next: config.start,
                physical_width: usize::from(config.channels),
                direct: true,
                ports: std::array::from_fn(|i| i as u16),
            },
            consumer,
        )
    }

    // Control thread only. Validated physical indices in packed order.
    pub(super) fn select_ports(&mut self, width: u16, order: &[u16]) {
        assert_eq!(order.len(), usize::from(self.plan.config.channels));
        assert!(order.iter().all(|&port| port < width));
        self.physical_width = usize::from(width);
        self.direct = self.physical_width == order.len()
            && order
                .iter()
                .enumerate()
                .all(|(i, &port)| usize::from(port) == i);
        self.ports[..order.len()].copy_from_slice(order);
    }

    #[cfg(target_os = "linux")]
    pub(super) fn driver_state(&self) -> (Config, Arc<Shared>) {
        (self.plan.config, self.shared.clone())
    }

    fn enter(&self) -> Result<(), InputError> {
        self.shared
            .gate
            .compare_exchange(0, BUSY, AcqRel, Acquire)
            .map(|_| ())
            .map_err(|_| InputError::Stopped)
    }

    pub(super) fn reject(&self, cause: InputError, at: i64, frames: usize) -> InputError {
        self.shared.rejected.store(frames, Relaxed);
        self.shared.observed.store(at, Relaxed);
        self.shared.fault.store(cause as u8, Release);
        self.shared.gate.store(STOP, Release);
        cause
    }

    /// Next expected unrolled input position, including skipped frames.
    pub fn next_frame(&self) -> i64 {
        self.next
    }

    /// Free queue capacity in whole frames. Offline producers may pace
    /// themselves with this value. Never spin or sleep in a live callback.
    pub fn free_frames(&self) -> usize {
        self.queue.slots() / usize::from(self.plan.config.channels)
    }

    /// Report a gap detected by the driver even if its timestamps advance
    /// continuously. Use 0 for an unknown number of lost frames.
    pub fn xrun(&mut self, missing: usize) -> Result<(), InputError> {
        self.enter()?;
        self.reject(InputError::Xrun, self.next, missing);
        Ok(())
    }

    /// One equally long slice per physical input. The slice order is the
    /// file order unless a recording group has selected specific channels.
    /// `at` is the absolute position of frame 0, after latency compensation.
    /// Returns the packed frame count, possibly zero. A punched stream can
    /// consume more input than it stores. See next_frame().
    pub fn push_planar(&mut self, at: i64, planes: &[&[f32]]) -> Result<usize, InputError> {
        let block = Block::Planar(planes);
        let n = self.enter_block(at, &block)?;
        self.push(at, n, block, 0)
    }

    /// Complete interleaved frames. Same timing and Stop rules as push_planar.
    pub fn push_interleaved(&mut self, at: i64, samples: &[f32]) -> Result<usize, InputError> {
        let block = Block::Interleaved(samples);
        let n = self.enter_block(at, &block)?;
        self.push(at, n, block, 0)
    }

    // Aligned pre-roll and ordinary capture share the same admission gate.
    // After Ok, the producer must either skip, reject or push this block.
    pub(super) fn enter_block(&self, at: i64, block: &Block<'_>) -> Result<usize, InputError> {
        self.enter()?;
        let width = self.physical_width;
        let (n, valid) = match block {
            Block::Planar(planes) => {
                let n = planes.first().map_or(0, |p| p.len());
                (
                    n,
                    planes.len() == width && planes.iter().all(|p| p.len() == n),
                )
            }
            Block::Interleaved(data) => (data.len() / width, data.len().is_multiple_of(width)),
        };
        if !valid || n == 0 || n > self.plan.config.max_block {
            return Err(self.reject(InputError::Shape, at, n));
        }
        Ok(n)
    }

    pub(super) fn skip(&self) {
        self.shared.gate.fetch_and(!BUSY, Release);
    }

    pub(super) fn stopped(&self) -> bool {
        self.shared.gate.load(Acquire) & STOP != 0
    }

    pub(super) fn push(
        &mut self,
        at: i64,
        n: usize,
        block: Block<'_>,
        skip: usize,
    ) -> Result<usize, InputError> {
        let consumed = self
            .plan
            .stop
            .map_or(n, |end| (end - self.next).min(n as i64) as usize);
        let Some(next) = self
            .next
            .checked_add(consumed as i64)
            .filter(|_| at == self.next)
        else {
            return Err(self.reject(InputError::Discontinuity, at, consumed));
        };
        let first_sample = self.plan.punch.before(at);
        let total = self.plan.punch.before(next);
        let count = (total - first_sample) as usize;
        let width = usize::from(self.plan.config.channels);
        let free = self.free_frames();
        if count > free {
            return Err(self.reject(InputError::Overrun, at, count));
        }

        // Slots cannot disappear between this producer's check and reserve.
        // Capacity, commits and disk reads are always multiples of a frame.
        let status = &self.shared;
        let level = self.plan.config.queue_frames - free + count;
        let admit = || {
            if level > status.high_water.load(Relaxed) {
                status.high_water.store(level, Relaxed);
            }
            status
                .received
                .store((next - self.plan.config.start) as u64, Release);
            status.accepted.store(total, Release);
        };
        if count == 0 {
            admit();
        } else if let Block::Interleaved(data) = block
            && self.direct
            && count == consumed
        {
            // Validate before making any part of the block visible. No
            // pre-roll, skipped loop gaps or hard-stop suffix may leak in.
            let pcm = &data[skip * width..(skip + count) * width];
            if !pcm.iter().copied().all(super::super::valid_sample) {
                return Err(self.reject(InputError::Sample, at, count));
            }
            admit();
            enqueue_direct(&mut self.queue, pcm);
        } else {
            // For a gather, keep a single traversal of potentially
            // non-contiguous source samples. Stage the whole reservation
            // until the final selected channel has passed validation.
            let mut chunk = self.queue.write_chunk(count * width).unwrap();
            let (first, second) = chunk.as_mut_slices();
            let frames = first
                .chunks_exact_mut(width)
                .chain(second.chunks_exact_mut(width));
            for (offset, row) in frames.enumerate() {
                let frame =
                    skip + (self.plan.punch.position(first_sample + offset as u64) - at) as usize;
                for (channel, out) in row.iter_mut().enumerate() {
                    let port = usize::from(self.ports[channel]);
                    let x = match block {
                        Block::Planar(p) => p[port][frame],
                        Block::Interleaved(data) => data[frame * self.physical_width + port],
                    };
                    if !super::super::valid_sample(x) {
                        // Nothing reaches the consumer, including prior channels.
                        drop(chunk);
                        return Err(self.reject(InputError::Sample, at, count));
                    }
                    *out = x.to_le_bytes();
                }
            }
            admit();
            chunk.commit_all();
        }
        self.next = next;
        if self.plan.stop == Some(next) {
            status.gate.store(STOP, Release);
        } else {
            status.gate.fetch_and(!BUSY, Release);
        }
        Ok(count)
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        if self.enter().is_ok() {
            self.reject(InputError::Disconnected, self.next, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::takes::start;

    #[test]
    fn direct_enqueue_removes_the_slot_prefill_and_commits_across_wraps() {
        static DEFAULTS: AtomicUsize = AtomicUsize::new(0);
        struct Counted(Sample);
        impl Default for Counted {
            fn default() -> Self {
                DEFAULTS.fetch_add(1, Relaxed);
                Self([0; 4])
            }
        }
        impl From<Sample> for Counted {
            fn from(word: Sample) -> Self {
                Self(word)
            }
        }
        let mut pcm = [0.; 1024 * 6];
        for (i, sample) in pcm.iter_mut().enumerate() {
            *sample = i as f32 / 65536.;
        }
        let (mut queue, mut receiver) = RingBuffer::<Counted>::new(pcm.len() + 6);
        // Original reservation primitive, without any sample assignments.
        queue.write_chunk(pcm.len()).unwrap().commit_all();
        receiver.read_chunk(pcm.len()).unwrap().commit_all();
        assert_eq!(DEFAULTS.swap(0, Relaxed), 6144);
        for _ in 0..3 {
            enqueue_direct(&mut queue, &pcm);
            assert_eq!(DEFAULTS.load(Relaxed), 0);
            let block = receiver.read_chunk(pcm.len()).unwrap();
            let (a, b) = block.as_slices();
            assert!(!a.is_empty() && !b.is_empty());
            for (slot, &expected) in a.iter().chain(b).zip(&pcm) {
                assert_eq!(slot.0, expected.to_le_bytes());
            }
            block.commit_all();
        }
    }

    #[test]
    fn bad_last_sample_cannot_commit_a_partial_wrap_or_reorder_a_full_width_bus() {
        let config = Config {
            channels: 2,
            rate: 48000,
            start: 17,
            max_block: 4,
            queue_frames: 5,
            end: None,
        };
        for reversed in [false, true] {
            let plan = Plan::new(config, None).unwrap();
            let (mut input, mut queue) = Input::prepare(plan, Arc::new(Shared::default()));
            input.select_ports(2, if reversed { &[1, 0] } else { &[0, 1] });
            assert_eq!(input.push_interleaved(17, &[1., 2., 3., 4., 5., 6.]), Ok(3));
            let chunk = queue.read_chunk(6).unwrap();
            assert_eq!(
                chunk.as_slices().0[0],
                if reversed { 2f32 } else { 1f32 }.to_le_bytes()
            );
            chunk.commit_all();
            let mut last = [1.; 8];
            last[7] = f32::NAN;
            assert_eq!(input.push_interleaved(20, &last), Err(InputError::Sample));
            assert_eq!(queue.slots(), 0);
            assert_eq!(input.next_frame(), 20);
            assert_eq!(input.shared.progress(config).accepted, 3);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn driver_xrun_during_the_final_in_flight_callback_is_not_hidden_by_stop() {
        let config = Config {
            channels: 2,
            rate: 48000,
            start: 17,
            max_block: 8,
            queue_frames: 8,
            end: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("final-xrun.wav");
        let (recorder, mut input) = start(&path, config).unwrap();
        input.enter().unwrap();
        recorder.request_stop();
        recorder.shared.driver_failure(InputError::Xrun);
        recorder.shared.driver_failure(InputError::Disconnected);
        assert_eq!(input.push(17, 1, Block::Interleaved(&[0.5, -1.]), 0), Ok(1));
        let failure = recorder.finish().unwrap_err();
        assert_eq!(failure.progress.loss.unwrap().cause, InputError::Xrun);
        assert_eq!(failure.partial.unwrap().frames(), 1);
        assert!(!path.exists());
    }

    #[test]
    fn stop_between_admission_and_commit_waits_for_the_last_frame() {
        let config = Config {
            channels: 2,
            rate: 48000,
            start: 17,
            max_block: 8,
            queue_frames: 8,
            end: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("in-flight.wav");
        let (recorder, mut input) = start(&path, config).unwrap();
        input.enter().unwrap();
        recorder.request_stop();
        assert!(!recorder.shared.closed());
        assert_eq!(input.push(17, 1, Block::Interleaved(&[0.5, -1.]), 0), Ok(1));
        assert!(recorder.shared.closed());
        assert_eq!(
            input.push_interleaved(18, &[0., 0.]),
            Err(InputError::Stopped)
        );
        assert_eq!(recorder.finish().unwrap().progress.written, 1);
        let mut reader = hound::WavReader::open(path).unwrap();
        assert_eq!(
            reader
                .samples::<f32>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [0.5, -1.]
        );
    }
}
