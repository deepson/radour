// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use daw_control::live_mic::adaptive::{AdaptiveMonitor, Limits, State};

fn bounds(prev: State, next: State, frames: usize, rate: u32, limits: Limits) {
    let allowed = f64::from(limits.slew_ppm_per_second) * frames as f64 / f64::from(rate);
    assert!((next.correction_ppm - prev.correction_ppm).abs() <= allowed + 1e-9);
    assert!(next.correction_ppm.abs() <= f64::from(limits.max_ppm));
    assert!((0.5..=2.0).contains(&next.input_per_output));
    assert!(next.filtered_frames.is_finite());
}

#[test]
fn three_minutes_unknown_clock_reversals_with_short_delivery_stalls() {
    // At 8 kHz the varying callback pattern repeats every 4 ms. Every two
    // seconds hold packets for 6 ms and release the entire burst together.
    const F: usize = 16;
    const RATE: u32 = 8000;
    const SECTION: u64 = 30 * RATE as u64;
    const DRIFT: [i64; 6] = [1400, -1200, 900, -500, 1000, -1400];
    const PERIODS: [usize; 8] = [1, 2, 4, 8, 7, 5, 3, 2];
    let route = stream(RATE);
    let p = Plan::new(route, route.rate, None, config(F, 16, 7)).unwrap();
    let limits = Limits::default();
    let mut adaptive = AdaptiveMonitor::new(p, limits).unwrap();
    let mut fixed = Monitor::new(p).unwrap();
    let mut seq = 0;
    let mut capture = 0u64;
    let mut now = 0;
    let mut tick = 0;
    let mut phase = 0.0f64;
    let mut averages = [0.0; 6];
    let mut sum_sq = 0.0;
    let mut max_change = 0.0f64;
    let mut max_error = 0.0f64;
    let mut out = [0.0; 8];
    let mut reference = [0.0; 8];
    let mut burst = 0;
    let mut fixed_end = None;
    heap::start();
    for (segment, drift) in DRIFT.into_iter().enumerate() {
        let until = (segment + 1) as u64 * SECTION;
        while now < until {
            let n = PERIODS[tick % PERIODS.len()];
            let mut arrived = 0;
            if now % 16_000 >= 48 {
                while capture >= (seq + 1) * F as u64 * 1_000_000 {
                    // A ramp exposes skipped/repeated samples at a ratio crossing.
                    let pcm: [f32; F] = std::array::from_fn(|i| (seq * F as u64 + i as u64) as f32);
                    let pkt = Packet {
                        stream: route,
                        seq,
                        pcm: &pcm,
                    };
                    assert_eq!(adaptive.push(pkt), Ok(Arrival::Accepted), "at {now}");
                    if fixed_end.is_none() {
                        let _ = fixed.push(pkt);
                    }
                    seq += 1;
                    arrived += 1;
                }
            }
            burst = burst.max(arrived);
            if fixed_end.is_none() && fixed.render(&mut reference[..n]).unwrap().end.is_some() {
                fixed_end = Some(now);
            }
            let before = adaptive.state();
            let status = adaptive.render(&mut out[..n]).unwrap();
            let after = adaptive.state();
            bounds(before, after, n, RATE, limits);
            max_change = max_change.max(
                (after.correction_ppm - before.correction_ppm).abs() * f64::from(RATE) / n as f64,
            );
            assert_eq!(status.lost, 0, "at {now}, {after:?}");
            assert_eq!(status.end, None);
            for (i, s) in out[..n].iter().enumerate() {
                if now + i as u64 >= p.latency_frames() {
                    max_error = max_error.max((f64::from(*s) - phase).abs());
                    phase += before.input_per_output;
                } else {
                    assert_eq!(s.to_bits(), 0);
                }
            }
            if now >= until - 5 * RATE as u64 {
                let difference = before.correction_ppm - drift as f64;
                sum_sq += difference * difference * n as f64;
                averages[segment] += before.correction_ppm * n as f64 / (5.0 * f64::from(RATE));
            }
            capture += n as u64 * (1_000_000 + drift) as u64;
            now += n as u64;
            tick += 1;
        }
    }
    let heap_ops = heap::stop();
    let rms = (sum_sq / (6.0 * 5.0 * f64::from(RATE))).sqrt();
    println!("RMS correction error over last five seconds of each section: {rms:.2} ppm");
    println!(
        "{tick} callbacks, {now} frames, ppm={averages:.1?}, max slew={max_change:.2}, burst={burst}, fixed end={fixed_end:?}, max error={max_error:.5}, heap={heap_ops}, {:?}",
        adaptive.feedback()
    );
    assert_eq!(heap_ops, 0);
    assert!(rms < 100.0);
    assert_eq!(tick, 360_000);
    assert_eq!(now, 1_440_000);
    assert!(fixed_end.is_some_and(|frame| frame < SECTION));
    assert_eq!(fixed.report().end, Some(End::TimedOut));
    assert_eq!(adaptive.report().outside, 0);
    assert_eq!(adaptive.report().late, 0);
    assert_eq!(adaptive.feedback().silent_frames, 0);
    assert!(burst >= 3);
    assert!(max_error < 0.125);
    for (actual, expected) in averages.into_iter().zip(DRIFT) {
        assert!(
            (actual - expected as f64).abs() < 100.0,
            "{actual} vs {expected}"
        );
    }
}

#[test]
fn crossing_unity_keeps_the_fractional_position_and_cached_lookahead() {
    const F: usize = 48;
    // At 4 ppm per callback the slew limiter forces an exact unity step
    // on callback 250 in both directions. The signal is still fractional.
    let limits = Limits {
        max_ppm: 1000,
        slew_ppm_per_second: 4000,
    };
    for (source, desired, final_ppm) in [(1001, 2, -1000.0), (999, 13, 1000.0)] {
        let p = plan(config(F, 16, 6), Some(span(source, 1000)));
        let mut m = AdaptiveMonitor::new(p, limits).unwrap();
        let mut out = [0.0; F];
        let mut seq = 0;
        let mut phase = 0.0f64;
        let mut startup = [1.; 338];
        let initial = m.state();
        m.render(&mut startup[..p.latency_frames() as usize])
            .unwrap();
        assert_eq!(initial, m.state());
        for tick in 0..600 {
            while m.feedback().buffered < desired {
                let pcm: [f32; F] = std::array::from_fn(|i| (seq * F + i) as f32);
                m.push(packet(seq as u64, &pcm)).unwrap();
                seq += 1;
            }
            let before = m.state();
            if tick == 250 {
                assert_eq!(before.input_per_output, 1.0);
                assert!(phase.fract() > 0.01 && phase.fract() < 0.99);
            }
            assert_eq!(m.render(&mut out).unwrap().lost, 0);
            bounds(before, m.state(), F, 48000, limits);
            for s in out {
                assert!((f64::from(s) - phase).abs() < 0.003, "at {phase}: {s}");
                phase += before.input_per_output;
            }
        }
        assert_eq!(m.state().correction_ppm, final_ppm);
    }
}

#[test]
fn boundaries_reject_invalid_settings_and_freeze_on_bad_callbacks() {
    let limits = Limits::default();
    let good = plan(config(16, 6, 2), None);
    for b in [config(8, 3, 0), config(8, 3, 2)] {
        assert!(matches!(
            AdaptiveMonitor::new(plan(b, None), limits),
            Err(Error::Window)
        ));
    }
    for bad in [
        Limits {
            max_ppm: 0,
            ..limits
        },
        Limits {
            max_ppm: 5001,
            ..limits
        },
        Limits {
            slew_ppm_per_second: 0,
            ..limits
        },
    ] {
        assert!(matches!(
            AdaptiveMonitor::new(good, bad),
            Err(Error::RateMismatch)
        ));
    }
    let seed = plan(config(8, 5, 2), Some(span(1004, 1000)));
    let mut m = AdaptiveMonitor::new(seed, limits).unwrap();
    assert_eq!(m.state().correction_ppm, 2500.);
    let state = m.state();
    let feedback = m.feedback();
    let mut huge = [1.; MAX_FRAMES + 1];
    assert_eq!(m.render(&mut huge), Err(Error::BlockSize));
    assert!(huge.iter().all(|v| v.to_bits() == 0));
    assert_eq!(m.render(&mut []), Err(Error::BlockSize));
    let mut stale = packet(0, &[0.; 8]);
    stale.stream.epoch += 1;
    assert_eq!(m.push(stale), Err(Error::WrongStream));
    assert_eq!((m.state(), m.feedback()), (state, feedback));
    m.push(packet(0, &[0.5; 8])).unwrap();
    m.revoke();
    let mut out = [1.; 128];
    assert_eq!(m.render(&mut out).unwrap().end, Some(End::Revoked));
    assert_eq!(m.state(), state);
    assert!(out.iter().all(|v| v.to_bits() == 0));
}

#[test]
fn local_pcm_survives_remote_gap_and_timeout_bit_for_bit_without_allocations() {
    const F: usize = 16;
    const COUNT: usize = 2048;
    let p = plan(config(F, 12, 5), None);
    let pcm: Vec<_> = (0..F * COUNT).map(value).collect();
    let mut dry = [0.; F];
    let mut out = [0.; F];
    let mut storage = vec![0.; pcm.len()];
    let mut capture = Capture::start(stream(48000), F, 0, &mut storage).unwrap();
    heap::start();
    let mut monitor = std::hint::black_box(AdaptiveMonitor::new(p, Limits::default()).unwrap());
    assert_eq!(heap::requested_bytes(), 4 * p.pcm_slots());
    assert_eq!(heap::stop(), 2);
    let mut late = false;
    let mut recovered = false;
    let mut terminal = None;
    heap::start();
    for (tick, input) in pcm.as_chunks::<F>().0.iter().enumerate() {
        let Captured::Published(pkt) = capture.capture(input).unwrap() else {
            panic!()
        };
        bypass(input, &mut dry).unwrap();
        bits(&dry, input);
        if tick < 1024 && tick != 350 {
            monitor.push(pkt).unwrap();
        }
        if tick == 370 {
            assert_eq!(monitor.push(packet(350, &[0.; F])), Err(Error::Late));
            late = true;
        }
        let before = monitor.state();
        let stats = monitor.feedback();
        let f = monitor.render(&mut out).unwrap();
        if stats.lost != f.lost || stats.silent_frames != f.silent_frames {
            assert_eq!(monitor.state(), before);
        }
        if tick == 500 && f.lost == 1 && out.iter().any(|v| *v != 0.0) {
            recovered = true;
        }
        if f.end.is_some() {
            if terminal.is_some() {
                bits(&out, &[0.; F]);
            }
            assert_eq!(*terminal.get_or_insert(before), monitor.state());
        }
    }
    let ops = heap::stop();
    assert_eq!(ops, 0);
    assert!(late && recovered && terminal.is_some());
    let f = monitor.feedback();
    assert_eq!((f.lost, f.late, f.end), (5, 1, Some(End::TimedOut)));
    assert_eq!(
        monitor.push(packet(1024, &[1.; F])),
        Err(Error::Inactive(End::TimedOut))
    );
    bits(capture.finish().samples(), &pcm);
    println!(
        "{} original and bypass frames bit exact including {} after disconnect, heap={ops}",
        pcm.len(),
        (COUNT - 1024) * F
    );
}

#[test]
fn equal_rate_aligned_packets_are_exact_and_never_chase_a_stable_queue() {
    let mut m = AdaptiveMonitor::new(plan(config(32, 12, 5), None), Limits::default()).unwrap();
    let state = m.state();
    let mut out = [1.; 32];
    for tick in 0..4096 {
        if tick != 0 {
            let input: [f32; 32] = std::array::from_fn(|i| value((tick - 1) * 32 + i));
            m.push(packet((tick - 1) as u64, &input)).unwrap();
        }
        m.render(&mut out).unwrap();
        assert_eq!(m.state(), state);
        if tick >= 6 {
            let expected: [f32; 32] = std::array::from_fn(|i| value((tick - 6) * 32 + i));
            bits(&out, &expected);
        }
    }
}

#[cfg(unix)]
#[test]
fn two_process_reversal_and_eof() {
    use daw_control::live_mic::pipe::{Listener, Source};
    use daw_control::local_collab::Link;
    const F: usize = 96;
    const PERIOD: usize = 64;
    const HZ: usize = 48000 / PERIOD;
    const HALF: usize = 12 * HZ;
    fn setup() -> Plan {
        plan(config(F, 16, 7), None)
    }
    fn producer(link: Link) {
        let mut wire = Source::join(link, setup()).unwrap();
        let mut seq = 0;
        let mut capture = 0u64;
        let mut batch = Vec::with_capacity(8);
        for tick in 0..HALF * 2 {
            batch.clear();
            // The producer alone knows the two capture rates. Hold delivery
            // for three local periods per second without stopping either clock.
            if tick % HZ >= 3 {
                while capture >= (seq + 1) * F as u64 * 1_000_000 {
                    batch.push(packet(seq, &[0.375; F]));
                    seq += 1;
                }
            }
            let reply = wire.send(&batch).unwrap();
            assert_eq!(reply.local_frames, (tick as u64 + 1) * PERIOD as u64);
            assert_eq!(reply.latency_frames, 768);
            assert_eq!(
                (reply.lost, reply.late, reply.silent_frames, reply.end),
                (0, 0, 0, None)
            );
            capture += PERIOD as u64 * if tick < HALF { 1_001_600 } else { 998_400 };
        }
        // Drop the only sending endpoint, with playable audio still queued.
    }
    fn listener(link: Link) {
        let limits = Limits::default();
        let mut m = AdaptiveMonitor::new(setup(), limits).unwrap();
        let mut wire = Listener::join(link, setup()).unwrap();
        let mut out = [0.0; PERIOD];
        let mut averages = [0.0; 2];
        for tick in 0..HALF * 2 {
            let packets = wire.receive().unwrap();
            let before = m.state();
            heap::start();
            for p in packets {
                m.push(p).unwrap();
            }
            let reply = m.render(&mut out).unwrap();
            assert_eq!(heap::stop(), 0);
            let after = m.state();
            bounds(before, after, PERIOD, 48000, limits);
            bits(&out, &[if tick < 12 { 0.0 } else { 0.375 }; PERIOD]);
            if tick % HALF >= HALF - 4 * HZ {
                averages[tick / HALF] += before.correction_ppm / (4 * HZ) as f64;
            }
            wire.reply(reply).unwrap();
        }
        let Err(err) = wire.receive() else {
            panic!("expected pipe EOF")
        };
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
        let at_eof = m.feedback();
        assert!(at_eof.buffered > 0);
        let mut heard_tail = false;
        for _ in 0..64 {
            let before = m.state();
            heap::start();
            let f = m.render(&mut out).unwrap();
            assert_eq!(heap::stop(), 0);
            if f.lost > 0 {
                assert_eq!(before, m.state());
            }
            if out.iter().all(|v| *v == 0.375) {
                heard_tail = true;
            }
        }
        let end = m.feedback();
        println!(
            "Listener pid={}, adaptive ppm={averages:.1?}, {at_eof:?}, drained to {:?} after {} gaps",
            std::process::id(),
            end.end,
            end.lost
        );
        assert!(heard_tail);
        assert_eq!((end.end, end.lost), (Some(End::TimedOut), 4));
        bits(&out, &[0.; PERIOD]);
        assert!((averages[0] - 1600.0).abs() < 200.);
        assert!((averages[1] + 1600.0).abs() < 200.);
    }
    super::ipc::run_pair("adaptive::two_process_reversal_and_eof", producer, listener);
}

#[test]
fn gradual_clock_ramp_across_44100_and_48000_follows_both_directions() {
    // One callback per simulated millisecond. Capture clock traverses a
    // triangle twice, from -800 ppm to +800 and back, in steps of one ppm.
    const F: usize = 64;
    let route = stream(44100);
    let p = Plan::new(route, 48000.try_into().unwrap(), None, config(F, 18, 8)).unwrap();
    let limits = Limits::default();
    let mut m = AdaptiveMonitor::new(p, limits).unwrap();
    let mut out = [0.0; 48];
    let mut capture = 0u64;
    let mut seq = 0;
    let mut peaks = [0.; 4];
    let mut error = 0.0f64;
    for ms in 0..32000 {
        let t = ms % 16000;
        let ppm = t.min(16000 - t) as i64 / 5 - 800;
        while capture >= (seq + 1) * F as u64 * 1_000_000_000 {
            m.push(Packet {
                stream: route,
                seq,
                pcm: &[0.125; F],
            })
            .unwrap();
            seq += 1;
        }
        let before = m.state();
        let reply = m.render(&mut out).unwrap();
        let after = m.state();
        bounds(before, after, 48, 48000, limits);
        assert!(
            (after.input_per_output - 44100.0 / 48000.0 * (1.0 + after.correction_ppm / 1e6)).abs()
                < 3e-15
        );
        error = error.max((after.filtered_frames - after.target_frames).abs());
        if ms % 8000 >= 7000 {
            peaks[ms / 8000] += before.correction_ppm / 1000.;
        }
        if ms as u64 * 48 >= p.latency_frames() {
            bits(&out, &[0.125; 48]);
        }
        assert_eq!((reply.end, reply.lost, reply.silent_frames), (None, 0, 0));
        capture += 44100 * (1_000_000 + ppm) as u64;
    }
    println!(
        "44.1 to 48 kHz, triangle ppm={peaks:.1?}, max filtered reserve error={error:.2} frames, {:?}",
        m.feedback()
    );
    assert!(error < F as f64);
    for (avg, sign) in peaks.into_iter().zip([1., -1., 1., -1.]) {
        assert!(avg * sign > 450.);
    }
}
