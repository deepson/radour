// SPDX-License-Identifier: GPL-3.0-or-later
use daw_control::live_mic::{Feedback, Monitor, Plan, bypass};
use daw_control::remote_input::{
    Arrival, Buffering, Capture, Captured, ClockPlan, ClockSpan, End, Error, MAX_FRAMES,
    MAX_PACKETS, Packet, Stream,
};

#[path = "live_mic/adaptive.rs"]
mod adaptive;

#[cfg(unix)]
#[path = "live_mic/ipc.rs"]
mod ipc;

fn stream(rate: u32) -> Stream {
    Stream {
        project: 49,
        source: 11,
        listener: 22,
        epoch: 17,
        rate: rate.try_into().unwrap(),
    }
}

fn config(frames: usize, window: usize, delay: usize) -> Buffering {
    Buffering {
        frames,
        window,
        delay,
        timeout: 4.try_into().unwrap(),
    }
}

fn span(source: u64, local: u64) -> ClockSpan {
    ClockSpan {
        source: source.try_into().unwrap(),
        local: local.try_into().unwrap(),
    }
}

fn plan(b: Buffering, measured: Option<ClockSpan>) -> Plan {
    Plan::new(stream(48000), 48000.try_into().unwrap(), measured, b).unwrap()
}

fn packet(seq: u64, pcm: &[f32]) -> Packet<'_> {
    Packet {
        stream: stream(48000),
        seq,
        pcm,
    }
}

fn value(i: usize) -> f32 {
    match i % 31 {
        0 => -0.0,
        1 => f32::from_bits(1),
        2 => -f32::MIN_POSITIVE,
        3 => -1.5,
        _ => ((i * 43) % 512) as f32 / 256.0 - 1.0,
    }
}

fn bits(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.to_bits(), y.to_bits());
    }
}

#[test]
fn plan_bounds_clock_window_and_exact_buffer_capacity() {
    let bad = |cfg, measured| Plan::new(stream(48000), 48000.try_into().unwrap(), measured, cfg);
    for b in [config(0, 2, 0), config(MAX_FRAMES + 1, 2, 0)] {
        assert!(matches!(bad(b, None), Err(Error::BlockSize)));
    }
    for b in [
        config(1, 0, 0),
        config(1, MAX_PACKETS + 1, 0),
        config(16, 3, 3),
    ] {
        assert!(matches!(bad(b, None), Err(Error::Window)));
    }
    let b = config(MAX_FRAMES, MAX_PACKETS, MAX_PACKETS - 1);
    let p = plan(b, None);
    assert_eq!(p.pcm_slots() * 4, 532480);
    assert_eq!(p.latency_frames(), 131072);
    assert_eq!(p.clock(), ClockPlan::BitExact);
    for interval in [span(1006, 1000), span(994, 1000), span(1, u64::MAX)] {
        assert!(matches!(bad(b, Some(interval)), Err(Error::RateMismatch)));
    }
    let huge = plan(b, Some(span(u64::MAX - 1, u64::MAX)));
    assert_eq!(huge.local_frame(u64::MAX), None);
    assert_eq!(huge.local_frame(1), Some(2));
    assert!(matches!(
        Plan::new(stream(192000), 48000.try_into().unwrap(), None, b),
        Err(Error::RateMismatch)
    ));
}

#[test]
fn equal_clocks_fill_every_window_without_overwriting_local_pcm() {
    for window in 1..=MAX_PACKETS {
        let p = plan(config(7, window, window - 1), None);
        let mut m = Monitor::new(p).unwrap();
        let data: Vec<_> = (0..window * 7).map(value).collect();
        let mut out = [9.; 7];
        for seq in (0..window).rev() {
            let frame = packet(seq as u64, &data[seq * 7..seq * 7 + 7]);
            assert_eq!(m.push(frame), Ok(Arrival::Accepted));
            assert_eq!(m.push(frame), Ok(Arrival::Duplicate));
        }
        assert_eq!(
            m.push(packet(window as u64, &[2.; 7])),
            Err(Error::OutsideWindow)
        );
        assert_eq!(m.feedback().buffered, window as u32);
        for _ in 0..window {
            m.render(&mut out).unwrap();
            bits(&out, &[0.; 7]);
        }
        for pcm in data.as_chunks::<7>().0 {
            m.render(&mut out).unwrap();
            bits(&out, pcm);
        }
        assert_eq!(m.feedback().buffered, 0);
        assert_eq!(m.feedback().peak_buffered, window as u32);
        assert_eq!(m.feedback().lost, 0);
        assert_eq!(m.report().reordered, window as u64 - 1);
    }
}

// A closed-form reference in source frames. No phase accumulator, packet
// cursor or playout state is shared with the implementation.
fn expected(t: u64, src: u64, dst: u64, missing: impl Fn(u64) -> bool) -> Option<f32> {
    let i = t * src / dst;
    let rem = t * src % dst;
    if missing(i) || (rem != 0 && missing(i + 1)) {
        return None;
    }
    if rem == 0 {
        return Some(value(i as usize));
    }
    let a = value(i as usize) as f64;
    let b = value(i as usize + 1) as f64;
    Some(((a * (dst - rem) as f64 + b * rem as f64) / dst as f64) as f32)
}

#[test]
fn rational_phase_matches_absolute_time_across_unrelated_periods() {
    for (rate, local, src, dst) in [
        (48000, 48000, 10001, 10000),
        (48000, 48000, 9999, 10000),
        (44100, 48000, 147, 160),
        (48000, 44100, 160, 147),
        (48000, 24000, 2, 1),
        (24000, 48000, 1, 2),
    ] {
        let p = Plan::new(
            stream(rate),
            local.try_into().unwrap(),
            Some(span(src, dst)),
            config(47, 12, 4),
        )
        .unwrap();
        let mut m = Monitor::new(p).unwrap();
        let start = (236 * dst).div_ceil(src);
        assert_eq!(p.latency_frames(), start);
        let mut seq = 0;
        let mut t = 0;
        for len in [17, 53, 31, 11].into_iter().cycle().take(2400) {
            let mut out = [0.0; 53];
            while m.feedback().buffered < 8 {
                let pcm: [f32; 47] = std::array::from_fn(|i| value(seq * 47 + i));
                m.push(Packet {
                    stream: stream(rate),
                    seq: seq as u64,
                    pcm: &pcm,
                })
                .unwrap();
                seq += 1;
            }
            m.render(&mut out[..len]).unwrap();
            for actual in &out[..len] {
                let reference = if t < start {
                    0.
                } else {
                    expected(t - start, src, dst, |_| false).unwrap()
                };
                assert!(
                    (*actual - reference).abs() <= 2e-7,
                    "{src}/{dst} at {t}: {actual} vs {reference}"
                );
                t += 1;
            }
        }
        assert_eq!(m.feedback().local_frames, t);
        assert_eq!(m.feedback().silent_frames, 0);
        assert_eq!(m.feedback().lost, 0);
    }
}

#[test]
fn missed_deadline_then_recovery_timeout_and_immediate_revoke() {
    let p = plan(config(4, 4, 0), None);
    let mut m = Monitor::new(p).unwrap();
    let mut block = [1.; 4];
    m.push(packet(1, &[3.; 4])).unwrap();
    let wait = m.render(&mut block).unwrap();
    assert_eq!(wait.silent_frames, 0);
    let hole = m.render(&mut block).unwrap();
    assert_eq!(hole.last_gap, Some(0));
    assert_eq!(hole.silent_frames, 4);
    bits(&block, &[0.; 4]);
    assert_eq!(m.push(packet(0, &[2.; 4])), Err(Error::Late));
    m.render(&mut block).unwrap();
    bits(&block, &[3.; 4]);
    let done = m.render(&mut [0.; 16]).unwrap();
    assert_eq!(
        (done.played, done.lost, done.late, done.last_gap),
        (1, 5, 1, Some(5))
    );
    assert_eq!(done.end, Some(End::TimedOut));
    assert_eq!(
        m.push(packet(6, &[2.; 4])),
        Err(Error::Inactive(End::TimedOut))
    );
    m.render(&mut block).unwrap();
    bits(&block, &[0.; 4]);
    m.revoke();
    assert_eq!(m.feedback().end, Some(End::TimedOut));

    let p = plan(config(8, 4, 0), Some(span(999, 1000)));
    let mut m = Monitor::new(p).unwrap();
    m.push(packet(0, &[4.; 8])).unwrap();
    m.push(packet(1, &[4.; 8])).unwrap();
    let mut start = [0.; 12];
    m.render(&mut start).unwrap();
    assert_eq!(start[11], 4.);
    m.revoke();
    let end = m.render(&mut block).unwrap();
    bits(&block, &[0.; 4]);
    assert_eq!(end.end, Some(End::Revoked));
    assert_eq!(m.report().discarded_on_revoke, 1);
}

#[test]
fn invalid_callbacks_are_silent_and_do_not_advance_time() {
    let mut m = Monitor::new(plan(config(8, 4, 1), None)).unwrap();
    let before = m.feedback();
    let mut out = [1.; MAX_FRAMES + 1];
    assert_eq!(m.render(&mut out), Err(Error::BlockSize));
    assert!(out.iter().all(|v| v.to_bits() == 0));
    assert_eq!(m.render(&mut []), Err(Error::BlockSize));
    let mut other = packet(0, &[4.; 8]);
    other.stream.epoch += 1;
    assert_eq!(m.push(other), Err(Error::WrongStream));
    assert_eq!(m.feedback(), before);
    let mut wrong = [1.; 4];
    assert_eq!(bypass(&[0.; 3], &mut wrong), Err(Error::BlockSize));
    bits(&wrong, &[0.; 4]);
}

#[test]
fn steady_state_callback_and_local_bypass_have_no_heap_traffic() {
    const N: usize = 128;
    const COUNT: usize = 1024;
    let input: Vec<_> = (0..N * COUNT).map(value).collect();
    let mut take = vec![0.0; input.len()];
    let mut capture = Capture::start(stream(48000), N, 0, &mut take).unwrap();
    let mut m = Monitor::new(plan(config(N, 8, 3), Some(span(1001, 1000)))).unwrap();
    let mut local = [0.; N];
    let mut remote = [0.; N];
    heap::start();
    drop(std::hint::black_box(vec![0u8; 32]));
    assert!(heap::stop() >= 2);
    heap::start();
    for (tick, block) in input.as_chunks::<N>().0.iter().enumerate() {
        let Captured::Published(p) = capture.capture(block).unwrap() else {
            panic!()
        };
        bypass(block, &mut local).unwrap();
        bits(&local, block);
        if tick % 32 != 15 {
            m.push(p).unwrap();
        }
        m.render(&mut remote).unwrap();
    }
    let report = m.feedback();
    let operations = heap::stop();
    assert_eq!(operations, 0);
    assert_eq!(report.lost, 32);
    assert_eq!(report.end, None);
    bits(capture.finish().samples(), &input);
    println!(
        "{} periods, {} exact local frames, {} gaps, {} heap operations",
        COUNT,
        input.len(),
        report.lost,
        operations
    );
}

#[test]
fn allocation_sizes_match_the_pcm_budget_at_setup() {
    for (frames, window) in [(1, 1), (96, 8), (MAX_FRAMES, MAX_PACKETS)] {
        let p = plan(config(frames, window, window - 1), None);
        heap::start();
        let monitor = std::hint::black_box(Monitor::new(p).unwrap());
        let allocated = heap::requested_bytes();
        let operations = heap::stop();
        assert_eq!(operations, 2);
        assert_eq!(allocated, 4 * p.pcm_slots());
        assert_eq!(monitor.feedback().buffered, 0);
        println!(
            "{} by {} packets, {} PCM bytes in two allocations",
            frames, window, allocated
        );
    }
}

// Test-only TLS probe adapted from tests/remote_input.rs. Count requested
// sizes separately from allocator operations, including frees in the latter.
mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static WATCH: Cell<Option<usize>> = const { Cell::new(None) };
        static BYTES: Cell<usize> = const { Cell::new(0) };
    }

    fn count(bytes: usize) {
        let _ = WATCH.try_with(|cell| {
            if let Some(n) = cell.get() {
                cell.set(Some(n.saturating_add(1)));
                let _ = BYTES.try_with(|b| b.set(b.get().saturating_add(bytes)));
            }
        });
    }

    pub fn requested_bytes() -> usize {
        BYTES.with(Cell::get)
    }
    pub fn start() {
        BYTES.with(|b| b.set(0));
        WATCH.with(|cell| cell.set(Some(0)));
    }
    pub fn stop() -> usize {
        WATCH.with(|cell| cell.take().unwrap())
    }

    struct Tracking;
    #[global_allocator]
    static ALLOCATOR: Tracking = Tracking;

    // SAFETY: forward all pointers, sizes and layouts unchanged to System.
    // The counter uses const-initialized TLS only and never accesses user data.
    unsafe impl GlobalAlloc for Tracking {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count(layout.size());
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count(layout.size());
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count(size);
            unsafe { System.realloc(ptr, layout, size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            count(0);
            unsafe { System.dealloc(ptr, layout) }
        }
    }
}

#[test]
fn same_jitter_trace_measures_the_cost_of_each_extra_packet() {
    // At 48 kHz, packets are 1 ms and the render callback takes 16 frames.
    const F: usize = 48;
    const COUNT: usize = 64;
    let jitter = [0usize, 32, 64, 96];
    for delay in 0..=3 {
        let p = plan(config(F, 5, delay), None);
        let mut m = Monitor::new(p).unwrap();
        let start = (1 + delay) * F;
        let mut first = None;
        let mut block = [0.; 16];
        for now in (0..start + COUNT * F).step_by(block.len()) {
            for seq in 0..COUNT {
                if now == (seq + 1) * F + jitter[seq % 4] {
                    let arrival = m.push(packet(seq as u64, &[1.; F]));
                    assert!(matches!(arrival, Ok(Arrival::Accepted) | Err(Error::Late)));
                }
            }
            m.render(&mut block).unwrap();
            for (offset, sample) in block.iter().enumerate() {
                let t = now + offset;
                let audible = t >= start && jitter[(t - start) / F % 4] <= delay * F;
                assert_eq!(*sample, if audible { 1.0 } else { 0.0 });
                if *sample != 0.0 {
                    first.get_or_insert(t);
                }
            }
        }
        let status = m.feedback();
        assert_eq!(first, Some(start));
        assert_eq!(status.latency_frames, start as u64);
        assert_eq!(status.lost, [48, 32, 0, 0][delay]);
        assert_eq!(status.silent_frames, status.lost * F as u64);
        assert_eq!(m.report().outside, 0);
        println!(
            "delay={delay}, first={start}, peak={}, missed={}",
            status.peak_buffered, status.lost
        );
    }
}

#[test]
fn matching_the_capture_clock_prevents_drift_to_both_edges_of_the_window() {
    // Same 64,000 output frames each time. Packet availability comes from the
    // simulated capture clock, independently of the monitor's chosen ratio.
    for src in [199u64, 201] {
        let run = |correct: bool| {
            let p = plan(config(32, 5, 2), correct.then(|| span(src, 200)));
            let mut m = Monitor::new(p).unwrap();
            let mut seq = 0;
            let mut out = [0.0; 32];
            for tick in 0..2000 {
                while (seq + 1) * 200 <= tick * src {
                    let result = m.push(packet(seq, &[0.5; 32]));
                    if correct {
                        assert_eq!(result, Ok(Arrival::Accepted));
                    } else if m.feedback().end.is_some() {
                        assert_eq!(result, Err(Error::Inactive(End::TimedOut)));
                    } else {
                        assert!(matches!(
                            result,
                            Ok(Arrival::Accepted) | Err(Error::Late | Error::OutsideWindow)
                        ));
                    }
                    seq += 1;
                }
                let f = m.render(&mut out).unwrap();
                if correct {
                    assert_eq!(f.lost, 0);
                    if tick * 32 >= p.latency_frames() {
                        bits(&out, &[0.5; 32]);
                    }
                }
            }
            (m.report(), m.feedback())
        };
        let (raw, _) = run(false);
        let (fixed, stats) = run(true);
        assert_eq!(raw.end, Some(End::TimedOut));
        assert_eq!(raw.lost, 4);
        if src < 200 {
            assert!(raw.late > 0);
        } else {
            assert!(raw.outside > 0);
        }
        assert_eq!((fixed.outside, fixed.late, fixed.lost), (0, 0, 0));
        assert_eq!(stats.silent_frames, 0);
        assert_eq!(stats.end, None);
        println!(
            "{src}:200, raw lost={} late={} outside={}, corrected lost=0 peak={}",
            raw.lost, raw.late, raw.outside, stats.peak_buffered
        );
    }
}
