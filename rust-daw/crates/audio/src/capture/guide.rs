// SPDX-License-Identifier: GPL-3.0-or-later
//! PipeWire guide. CPAL 0.18.2 exposes PipeWire graph times in the same
//! monotonic domain. Do not compare timestamps from unrelated host clocks.
use super::{Acquire, Arc, AtomicBool, AtomicUsize, Release, Result, Status};
use crate::Pcm;
use cpal::traits::DeviceTrait;
use std::sync::atomic::AtomicU64;

pub struct Guide {
    pub pcm: Pcm,
    pub at: usize,
    /// Additional measured round trip in session frames. Positive moves
    /// the material earlier, keeping the region start at the playhead.
    pub correction: i32,
}
pub(super) struct Alignment {
    rate: u32,
    correction: i32,
    warmup: usize,
    length: usize,
    playback_ns: AtomicU64,
    pub played: AtomicUsize,
    pub trim: AtomicUsize,
    pub fault: AtomicBool,
}

#[derive(Default)]
pub(super) struct Cycle {
    previous: Option<(u64, usize)>,
}

impl Cycle {
    // A changed quantum or a missed period invalidates the alignment.
    // Tolerate scheduler jitter but not a whole missing or repeated block.
    fn check(&mut self, now: u64, frames: usize, rate: u32) -> bool {
        let same_size = self.previous.is_none_or(|(_, size)| size == frames);
        self.contiguous(now, frames, rate) && same_size
    }

    // JACK can change period between calls. Measure the elapsed time against
    // the preceding block, not the size of the block that just arrived.
    pub(super) fn contiguous(&mut self, now: u64, frames: usize, rate: u32) -> bool {
        let Some((last, size)) = self.previous.replace((now, frames)) else {
            return now != 0;
        };
        let duration = size as u128 * 1_000_000_000;
        (u128::from(now.saturating_sub(last)) * u128::from(rate)).abs_diff(duration) < duration / 2
    }
}

impl Alignment {
    pub fn new(guide: &Guide, rate: u32) -> Result<Self> {
        if guide.at >= guide.pcm.len() {
            return Err("После курсора нет фонограммы".into());
        }
        if guide.correction.unsigned_abs() > rate / 2 {
            return Err("Поправка задержки должна быть в пределах ±0,5 с".into());
        }
        Ok(Self {
            rate,
            correction: guide.correction,
            warmup: (rate / 20) as usize + guide.correction.min(0).unsigned_abs() as usize,
            length: guide.pcm.len() - guide.at,
            playback_ns: AtomicU64::new(0),
            played: AtomicUsize::new(0),
            trim: AtomicUsize::new(0),
            fault: AtomicBool::new(false),
        })
    }

    pub fn done(&self) -> bool {
        self.played.load(Acquire) == self.length
    }

    pub fn input(&self, cycle: &mut Cycle, written: usize, len: usize, now: u64, capture: u64) {
        if len == 0 || self.fault.load(Acquire) {
            return;
        }
        let start = self.playback_ns.load(Acquire);
        if start == 0 {
            return;
        }
        if !cycle.check(now, len, self.rate) {
            self.fault.store(true, Release);
            return;
        }
        if self.trim.load(Acquire) != 0 {
            return;
        }
        // CPAL's asynchronous PipeWire input hands us the preceding
        // quantum. capture includes driver delay, but not this extra block.
        // Anchor at a live input cycle near playback, not UI button time.
        let delta = i128::from(start) - i128::from(capture);
        let ns = delta * i128::from(self.rate);
        let shift = (ns + ns.signum() * 500_000_000) / 1_000_000_000;
        let trim = written as i128 + shift + len as i128 + i128::from(self.correction);
        if capture == 0 || delta.abs() > 2_000_000_000 || trim <= 0 {
            self.fault.store(true, Release);
        } else {
            self.trim.store(trim as usize, Release);
        }
    }

    fn output(&self, cycle: &mut Cycle, samples: &[f32], out: &mut [f32], now: u64, playback: u64) {
        let frame = self.played.load(Acquire);
        let size = out.len() / 2;
        if size == 0 || frame >= self.length || self.fault.load(Acquire) {
            return;
        }
        if playback < now || !cycle.check(now, size, self.rate) {
            self.fault.store(true, Release);
            return;
        }
        if frame == 0 {
            self.playback_ns.store(playback, Release);
        }
        let n = size.min(self.length - frame);
        for (pair, x) in out
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(&samples[frame..frame + n])
        {
            pair.fill(x.clamp(-1., 1.));
        }
        self.played.store(frame + n, Release);
    }
}

pub(super) fn open(
    device: cpal::Device,
    guide: Guide,
    rate: u32,
    state: Arc<Status>,
) -> Result<cpal::Stream> {
    let errors = state.clone();
    let mut cycle = Cycle::default();
    let cfg = cpal::StreamConfig {
        channels: 2,
        sample_rate: rate,
        buffer_size: cpal::BufferSize::Default,
    };
    Ok(device.build_output_stream(
        cfg,
        move |buf: &mut [f32], info| {
            buf.fill(0.);
            let Some(sync) = &state.guide else { return };
            if state.frames.load(Acquire) < sync.warmup
                || state.error.load(Acquire)
                || state.full.load(Acquire)
            {
                return;
            }
            let t = info.timestamp();
            sync.output(
                &mut cycle,
                &guide.pcm[guide.at..],
                buf,
                t.callback.as_nanos() as u64,
                t.playback.as_nanos() as u64,
            );
        },
        move |_| errors.error.store(true, Release),
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn guide(correction: i32) -> Guide {
        Guide {
            pcm: vec![0.9, -0.75, 0.5, 1.5].into(),
            at: 1,
            correction,
        }
    }
    #[test]
    fn loopback_timestamps_and_manual_offset_are_applied_once() {
        for rate in [44100, 48000, 96000] {
            for len in [128, 256, 1024] {
                for correction in [-43, 0, 37] {
                    let sync = Alignment::new(&guide(correction), rate).unwrap();
                    let block = len as u64 * 1_000_000_000 / u64::from(rate);
                    let mut cycle = Cycle::default();
                    sync.input(&mut cycle, 0, len, block, block);
                    assert_eq!(sync.trim.load(Acquire), 0);
                    sync.playback_ns.store(block * 11, Release);
                    // One block on the output, one for async input and
                    // two blocks of additional reported capture delay.
                    sync.input(&mut cycle, len * 10, len, block * 10, block * 8);
                    sync.input(&mut cycle, len * 11, len, block * 11, block * 9);
                    assert_eq!(
                        sync.trim.load(Acquire),
                        (14 * len).checked_add_signed(correction as isize).unwrap()
                    );
                    assert!(!sync.fault.load(Acquire));
                }
            }
        }
    }
    #[test]
    fn output_is_stereo_from_cursor_and_never_wraps_at_eof() {
        let g = guide(0);
        let sync = Alignment::new(&g, 48000).unwrap();
        let data = &g.pcm[g.at..];
        let mut cycle = Cycle::default();
        let mut block = [0.; 4];
        sync.output(&mut cycle, data, &mut block, 1, 400);
        assert_eq!(block, [-0.75, -0.75, 0.5, 0.5]);
        assert!(!sync.done());
        let mut tail = [0.; 4];
        sync.output(&mut cycle, data, &mut tail, 41667, 42067);
        assert_eq!(tail, [1., 1., 0., 0.]);
        assert!(sync.done());
        assert_eq!(sync.playback_ns.load(Acquire), 400);
        let mut silence = [0.; 4];
        sync.output(&mut cycle, data, &mut silence, 83334, 83734);
        assert_eq!(silence, [0.; 4]);
    }
    #[test]
    fn discontinuity_and_changed_quantum_prevent_import() {
        for (next, len) in [(1, 480), (20_000_001, 480), (10_000_001, 240)] {
            let sync = Alignment::new(&guide(0), 48000).unwrap();
            let mut cycle = Cycle::default();
            sync.playback_ns.store(10_000_001, Release);
            sync.input(&mut cycle, 4800, 480, 1, 1);
            sync.input(&mut cycle, 5280, len, next, next);
            assert!(sync.fault.load(Acquire));
        }
    }
    #[test]
    fn reject_empty_guide_and_extreme_calibration() {
        let mut g = guide(0);
        g.at = g.pcm.len();
        assert!(Alignment::new(&g, 48000).is_err());
        for v in [24001, -24001, i32::MIN] {
            assert!(Alignment::new(&guide(v), 48000).is_err());
        }
    }
}
