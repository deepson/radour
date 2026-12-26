// SPDX-License-Identifier: GPL-3.0-or-later
use daw_control::remote_input::{
    Arrival, Buffering, Capture, Captured, ClockPlan, ClockSpan, End, Error, MAX_FRAMES,
    MAX_PACKETS, Packet, Playout, RemoteInput, Stream,
};
use std::io;

fn stream() -> Stream {
    Stream {
        project: 7,
        source: 43,
        listener: 51,
        epoch: 9,
        rate: 48000.try_into().unwrap(),
    }
}

fn config() -> Buffering {
    Buffering {
        frames: 4,
        window: 4,
        delay: 0,
        timeout: 2.try_into().unwrap(),
    }
}

fn subscribe(first: u64, buffering: Buffering) -> RemoteInput {
    RemoteInput::subscribe(stream(), stream().rate, first, buffering).unwrap()
}

fn packet(seq: u64, pcm: &[f32]) -> Packet<'_> {
    Packet {
        stream: stream(),
        seq,
        pcm,
    }
}

fn send<'a>(capture: &mut Capture<'_>, input: &'a [f32]) -> Packet<'a> {
    let Captured::Published(p) = capture.capture(input).unwrap() else {
        panic!("publication stopped")
    };
    p
}

fn assert_bits(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().zip(expected) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

fn synthetic(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| match i % 19 {
            0 => -0.0,
            1 => 0.0,
            2 => f32::from_bits(1),
            3 => -f32::MIN_POSITIVE,
            4 => 1.25,
            5 => -1.5,
            _ => ((i * 197) % 2048) as f32 / 1024.0 - 1.0,
        })
        .collect()
}

#[test]
fn permutations_and_ring_turns_are_bit_exact() {
    let input = synthetic(4 * 3 * 6);
    let mut storage = vec![0.0; input.len()];
    let mut capture = Capture::start(stream(), 4, 17, &mut storage).unwrap();
    let mut remote = subscribe(
        17,
        Buffering {
            window: 3,
            delay: 2,
            ..config()
        },
    );
    let mut out = [7.0; 4];
    let mut seq = 17;
    for (round, order) in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
    .into_iter()
    .enumerate()
    {
        let start = round * 12;
        let blocks: [Packet; 3] =
            std::array::from_fn(|i| send(&mut capture, &input[start + i * 4..][..4]));
        for i in order {
            assert_eq!(remote.push(blocks[i]), Ok(Arrival::Accepted));
            assert_eq!(remote.push(blocks[i]), Ok(Arrival::Duplicate));
        }
        assert_eq!(remote.report().buffered, 3);
        if round == 0 {
            for _ in 0..2 {
                assert_eq!(remote.render(&mut out), Ok(Playout::Priming));
                assert_bits(&out, &[0.0; 4]);
            }
        }
        for block in blocks {
            assert_eq!(remote.render(&mut out), Ok(Playout::Audio(seq)));
            assert_bits(&out, block.pcm);
            seq += 1;
        }
    }
    let report = remote.report();
    assert_eq!(
        (report.accepted, report.played, report.duplicates),
        (18, 18, 18)
    );
    assert_eq!((report.reordered, report.lost, report.buffered), (7, 0, 0));
    assert_bits(capture.finish().samples(), &input);
}

#[test]
fn deadline_consumes_one_period_and_timeout_is_terminal() {
    let mut remote = subscribe(100, config());
    let mut out = [2.0; 4];
    let later = packet(103, &[-0.0, 1.0, 2.0, 3.0]);
    remote.push(later).unwrap();
    // A buffered future period survives even a gap longer than the idle timeout.
    for seq in 100..103 {
        out.fill(3.0);
        assert_eq!(remote.render(&mut out), Ok(Playout::Gap(seq)));
        assert_bits(&out, &[0.0; 4]);
        assert_eq!(remote.push(packet(seq, &[0.75; 4])), Err(Error::Late));
    }
    assert_eq!(remote.render(&mut out), Ok(Playout::Audio(103)));
    assert_bits(&out, later.pcm);
    assert_eq!(remote.render(&mut out), Ok(Playout::Gap(104)));
    assert_eq!(remote.render(&mut out), Ok(Playout::Timeout(105)));
    assert_eq!(
        remote.push(packet(106, &[0.0; 4])),
        Err(Error::Inactive(End::TimedOut))
    );
    out.fill(1.0);
    assert_eq!(remote.render(&mut out), Err(Error::Inactive(End::TimedOut)));
    assert_bits(&out, &[0.0; 4]);
    let report = remote.report();
    assert_eq!(
        (report.played, report.lost, report.late, report.longest_gap),
        (1, 5, 3, 3)
    );
    assert_eq!(report.end, Some(End::TimedOut));
}

#[test]
fn malformed_or_colliding_packets_never_overwrite_an_accepted_slot() {
    let mut remote = subscribe(12, config());
    let block = packet(12, &[-0.0, 0.25, 0.5, 1.0]);
    remote.push(block).unwrap();
    assert_eq!(
        remote.push(packet(12, &[0.0, 0.25, 0.5, 1.0])),
        Err(Error::Conflict)
    );
    assert_eq!(
        remote.push(packet(16, &[1.0; 4])),
        Err(Error::OutsideWindow)
    );
    assert_eq!(remote.push(packet(13, &[0.0; 3])), Err(Error::BlockSize));
    for sample in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(remote.push(packet(13, &[sample; 4])), Err(Error::NonFinite));
    }
    for stream in [
        Stream {
            project: 99,
            ..stream()
        },
        Stream {
            epoch: 100,
            ..stream()
        },
        Stream {
            listener: 55,
            ..stream()
        },
        Stream {
            source: 999,
            ..stream()
        },
        Stream {
            rate: 44100.try_into().unwrap(),
            ..stream()
        },
    ] {
        assert_eq!(
            remote.push(Packet { stream, ..block }),
            Err(Error::WrongStream)
        );
    }
    let mut wrong = [1.0; 3];
    assert_eq!(remote.render(&mut wrong), Err(Error::BlockSize));
    assert_bits(&wrong, &[0.0; 3]);
    let mut out = [0.0; 4];
    assert_eq!(remote.render(&mut out), Ok(Playout::Audio(12)));
    assert_bits(&out, block.pcm);
    let report = remote.report();
    assert_eq!(
        (report.conflicts, report.outside, report.invalid),
        (1, 1, 9)
    );
    assert_eq!((report.accepted, report.played, report.lost), (1, 1, 0));
}

#[test]
fn loss_timeout_and_revocation_do_not_interrupt_capture() {
    let input = synthetic(32);
    let mut storage = [0.0; 32];
    let mut capture = Capture::start(stream(), 4, 0, &mut storage).unwrap();
    let mut monitor = subscribe(0, config());
    let mut out = [0.0; 4];
    for (i, pcm) in input.as_chunks::<4>().0.iter().enumerate() {
        if i < 4 {
            let p = send(&mut capture, pcm);
            assert_eq!(p.seq, i as u64);
            if i == 0 {
                monitor.push(p).unwrap();
            }
            if i == 3 {
                assert_eq!(monitor.push(p), Err(Error::Inactive(End::TimedOut)));
            }
        } else {
            capture.revoke();
            assert!(matches!(
                capture.capture(pcm),
                Ok(Captured::LocalOnly(End::Revoked))
            ));
        }
        let result = monitor.render(&mut out);
        match i {
            0 => assert_bits(&out, pcm),
            1 => assert_eq!(result, Ok(Playout::Gap(1))),
            2 => assert_eq!(result, Ok(Playout::Timeout(2))),
            _ => assert_eq!(result, Err(Error::Inactive(End::TimedOut))),
        }
    }
    let original = capture.finish();
    assert_bits(original.samples(), &input);
    assert_eq!(original.rate(), stream().rate);
}

#[test]
fn revoke_drops_buffered_audio_and_old_epoch_cannot_return() {
    let mut remote = subscribe(5, config());
    let p = packet(5, &[0.75; 4]);
    remote.push(p).unwrap();
    remote.revoke();
    let mut out = [5.0; 4];
    assert_eq!(remote.render(&mut out), Err(Error::Inactive(End::Revoked)));
    assert_eq!(remote.push(p), Err(Error::Inactive(End::Revoked)));
    remote.revoke();
    assert_eq!(remote.report().buffered, 0);
    assert_eq!(remote.report().discarded_on_revoke, 1);
    assert_bits(&out, &[0.0; 4]);
    let fresh = Stream {
        epoch: 10,
        ..stream()
    };
    let mut remote = RemoteInput::subscribe(fresh, fresh.rate, 5, config()).unwrap();
    assert_eq!(remote.push(p), Err(Error::WrongStream));
    remote.push(Packet { stream: fresh, ..p }).unwrap();
    assert_eq!(remote.render(&mut out), Ok(Playout::Audio(5)));
    assert_bits(&out, p.pcm);
}

#[test]
fn no_sequence_wrap_or_partial_overwrite_on_storage_exhaustion() {
    let mut storage = [9.0; 13];
    let mut capture = Capture::start(stream(), 4, u64::MAX - 1, &mut storage).unwrap();
    let mut remote = subscribe(
        u64::MAX - 1,
        Buffering {
            window: MAX_PACKETS,
            ..config()
        },
    );
    let a = send(&mut capture, &[1.0; 4]);
    let b = send(&mut capture, &[2.0; 4]);
    assert_eq!(b.seq, u64::MAX);
    remote.push(b).unwrap();
    remote.push(a).unwrap();
    let mut out = [0.0; 4];
    for p in [a, b] {
        assert_eq!(remote.render(&mut out), Ok(Playout::Audio(p.seq)));
        assert_bits(&out, p.pcm);
    }
    assert_eq!(
        remote.render(&mut out),
        Err(Error::Inactive(End::Exhausted))
    );
    assert!(matches!(
        capture.capture(&[3.0; 4]),
        Ok(Captured::LocalOnly(End::Exhausted))
    ));
    assert!(matches!(
        capture.capture(&[4.0; 4]),
        Err(Error::StorageFull)
    ));
    assert_eq!(
        capture.finish().samples(),
        &[1., 1., 1., 1., 2., 2., 2., 2., 3., 3., 3., 3.]
    );
    assert_eq!(storage[12], 9.0);
}

#[test]
fn check_limits_before_allocating_or_advancing() {
    for frames in [0, MAX_FRAMES + 1, usize::MAX] {
        assert!(matches!(
            RemoteInput::subscribe(stream(), stream().rate, 0, Buffering { frames, ..config() }),
            Err(Error::BlockSize)
        ));
    }
    for (window, delay) in [
        (0, 0),
        (1, 1),
        (64, 64),
        (MAX_PACKETS + 1, 1),
        (usize::MAX, 1),
    ] {
        assert!(matches!(
            RemoteInput::subscribe(
                stream(),
                stream().rate,
                0,
                Buffering {
                    window,
                    delay,
                    ..config()
                }
            ),
            Err(Error::Window)
        ));
    }
    assert!(matches!(
        RemoteInput::subscribe(
            Stream {
                listener: stream().source,
                ..stream()
            },
            stream().rate,
            0,
            config()
        ),
        Err(Error::WrongStream)
    ));
    let mut storage = [0.0; 4];
    let mut capture = Capture::start(stream(), 4, 79, &mut storage).unwrap();
    assert!(matches!(capture.capture(&[1.0; 5]), Err(Error::BlockSize)));
    assert_eq!(send(&mut capture, &[0.125; 4]).seq, 79);
}

#[test]
fn nominal_rate_and_measured_clock_skew_are_distinct() {
    let s = stream();
    assert_eq!(s.clock_plan(s.rate, None), ClockPlan::BitExact);
    let local = 44100.try_into().unwrap();
    assert!(matches!(
        RemoteInput::subscribe(s, local, 0, config()),
        Err(Error::RateMismatch)
    ));
    let ClockPlan::ResampleMonitor {
        input_per_output,
        skew_ppm,
    } = s.clock_plan(local, None)
    else {
        panic!()
    };
    assert_eq!(input_per_output, 48000.0 / 44100.0);
    assert_eq!(skew_ppm, 0.0);
    for (source, ppm) in [(480048u64, 100.0), (479952u64, -100.0)] {
        let measured = ClockSpan {
            source: source.try_into().unwrap(),
            local: 480000.try_into().unwrap(),
        };
        let ClockPlan::ResampleMonitor {
            input_per_output,
            skew_ppm,
        } = s.clock_plan(s.rate, Some(measured))
        else {
            panic!()
        };
        assert_eq!(skew_ppm, ppm);
        assert!((input_per_output - (1.0 + ppm / 1e6)).abs() < 1e-12);
    }
}

#[test]
fn failed_write_can_be_retried_without_changing_original() {
    struct Full;
    impl io::Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::StorageFull))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let input = synthetic(256);
    let mut storage = [0.0; 256];
    let mut capture = Capture::start(stream(), 256, 0, &mut storage).unwrap();
    send(&mut capture, &input);
    let original = capture.finish();
    assert_eq!(
        original.write_wav(Full).unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    let mut wav = vec![];
    original.write_wav(&mut wav).unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[4..8], &((wav.len() - 8) as u32).to_le_bytes());
    assert_eq!(&wav[24..28], &48000u32.to_le_bytes());
    assert_eq!(&wav[46..50], &256u32.to_le_bytes());
    assert_eq!(
        &wav[58..],
        input
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    );
    assert_bits(original.samples(), &input);
}

// This allocator is confined to the integration test executable. Thread-local
// counters exclude allocations by the test harness and concurrently run tests.
mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static WATCH: Cell<Option<usize>> = const { Cell::new(None) };
    }

    fn count() {
        let _ = WATCH.try_with(|cell| {
            if let Some(n) = cell.get() {
                cell.set(Some(n.saturating_add(1)));
            }
        });
    }

    pub fn start() {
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
            count();
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(ptr, layout, size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            count();
            unsafe { System.dealloc(ptr, layout) }
        }
    }
}

#[test]
fn one_duplex_callback_owner_no_heap_activity() {
    const FRAMES: usize = 256;
    const PERIODS: usize = 1024;
    let input = synthetic(FRAMES * PERIODS);
    let mut storage = vec![0.0; input.len()];
    let mut capture = Capture::start(stream(), FRAMES, 0, &mut storage).unwrap();
    let mut remote = subscribe(
        0,
        Buffering {
            frames: FRAMES,
            window: 4,
            delay: 1,
            ..config()
        },
    );
    let mut out = [0.0; FRAMES];
    // Positive control outside the measured callbacks.
    heap::start();
    drop(std::hint::black_box(vec![0u8; 32]));
    assert!(heap::stop() >= 2);
    heap::start();
    for (period, pcm) in input.as_chunks::<FRAMES>().0.iter().enumerate() {
        let p = send(&mut capture, pcm);
        if period % 16 != 0 {
            assert_eq!(remote.push(p), Ok(Arrival::Accepted));
            assert_eq!(remote.push(p), Ok(Arrival::Duplicate));
        }
        let status = remote.render(&mut out).unwrap();
        if period == 0 {
            assert_eq!(status, Playout::Priming);
        } else if (period - 1) % 16 == 0 {
            assert_eq!(status, Playout::Gap(period as u64 - 1));
            assert_bits(&out, &[0.0; FRAMES]);
        } else {
            assert_eq!(status, Playout::Audio(period as u64 - 1));
            assert_bits(&out, &input[(period - 1) * FRAMES..period * FRAMES]);
        }
    }
    assert_eq!(remote.render(&mut out), Ok(Playout::Audio(1023)));
    assert_eq!(remote.render(&mut out), Ok(Playout::Gap(1024)));
    assert_eq!(remote.render(&mut out), Ok(Playout::Timeout(1025)));
    let report = remote.report();
    capture.revoke();
    remote.revoke();
    assert_eq!(heap::stop(), 0);
    assert_eq!(remote.report(), report);
    assert_eq!(
        (report.played, report.lost, report.duplicates),
        (960, 66, 960)
    );
    assert_bits(capture.finish().samples(), &input);
    println!(
        "1024 duplex periods, {} played, {} lost incl. timeout, 0 heap operations",
        report.played, report.lost
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "independent offline WAV decode with /usr/bin/ffmpeg"]
fn external_decode_of_original_after_monitor_loss() {
    use std::{fs, process::Command};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("take.wav");
    let samples = synthetic(48000);
    let mut storage = vec![0.0; samples.len()];
    let mut capture = Capture::start(stream(), 480, 1, &mut storage).unwrap();
    let mut monitor = subscribe(
        1,
        Buffering {
            frames: 480,
            ..config()
        },
    );
    let mut out = [0.0; 480];
    for block in samples.as_chunks::<480>().0 {
        let p = send(&mut capture, block);
        if p.seq <= 3 {
            monitor.push(p).unwrap();
        }
        let _ = monitor.render(&mut out);
    }
    assert_eq!(monitor.report().end, Some(End::TimedOut));
    let take = capture.finish();
    take.write_wav(fs::File::create_new(&path).unwrap())
        .unwrap();
    let decoded = Command::new("/usr/bin/ffmpeg")
        .env_clear()
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-i",
        ])
        .arg(&path)
        .args([
            "-map",
            "0:a:0",
            "-threads",
            "1",
            "-c:a",
            "pcm_f32le",
            "-f",
            "f32le",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    assert_eq!(decoded.stdout.len(), samples.len() * 4);
    for (bytes, sample) in decoded.stdout.as_chunks::<4>().0.iter().zip(&samples) {
        assert_eq!(*bytes, sample.to_le_bytes());
    }
    println!(
        "48000 frames, {} bytes decoded bit-exactly, 3 monitored packets",
        decoded.stdout.len()
    );
}
#[test]
fn all_window_sizes_handle_wraparound_holes_and_reverse_arrival() {
    // Independent expected signal: frame value = packet number, every seventh
    // packet dropped. Exercise non-power-of-two rings and the highest slot bit.
    for window in 1..=MAX_PACKETS {
        let mut remote = subscribe(
            13,
            Buffering {
                window,
                delay: window - 1,
                ..config()
            },
        );
        let mut out = [0.0; 4];
        let mut lost = 0;
        for turn in 0..3 {
            let start = 13 + (turn * window) as u64;
            let ids = start..start + window as u64;
            for seq in ids.clone().rev() {
                if seq % 7 != 3 {
                    assert_eq!(
                        remote.push(packet(seq, &[seq as f32; 4])),
                        Ok(Arrival::Accepted)
                    );
                }
            }
            if turn == 0 {
                for _ in 1..window {
                    assert_eq!(remote.render(&mut out), Ok(Playout::Priming));
                }
            }
            for seq in ids {
                if seq % 7 == 3 {
                    lost += 1;
                    assert_eq!(remote.render(&mut out), Ok(Playout::Gap(seq)));
                    assert_bits(&out, &[0.0; 4]);
                } else {
                    assert_eq!(remote.render(&mut out), Ok(Playout::Audio(seq)));
                    assert_bits(&out, &[seq as f32; 4]);
                }
            }
        }
        let report = remote.report();
        assert_eq!(report.lost, lost);
        assert_eq!(report.played + report.lost, 3 * window as u64);
        assert_eq!(report.buffered, 0);
    }
}
