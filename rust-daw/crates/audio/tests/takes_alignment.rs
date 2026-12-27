// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(unix, target_has_atomic = "64"))]
#[path = "support/realtime.rs"]
mod realtime;
use daw_lab_audio::{
    capture::takes::{
        Alignment::{self, CaptureTime, ExistingMaterial},
        Config, InputError, LatencyUpdate, PassTable, start_aligned,
    },
    wave::WaveLayout,
};
use std::{
    fmt::Write,
    fs::File,
    io::{ErrorKind, Write as _},
    process::{Command, Stdio},
};

const CUE: i64 = 3821;
const FIRST: i64 = 12013;
const LAST: i64 = 24516;
const CONFIG: Config = Config {
    start: CUE,
    end: Some(LAST),
    rate: 48000,
    channels: 2,
    max_block: 4096,
    queue_frames: 16384,
};

#[derive(Debug)]
struct Trial {
    config: Config,
    punch_in: i64,
    alignment: Alignment,
    sizes: Vec<usize>,
    update: Option<(i64, u32, LatencyUpdate)>,
    // Expected physical impulse displacement, specified independently
    // of the Rust alignment adapter and C++ reference.
    displacement: i64,
}

fn regular(period: u32) -> Trial {
    // Same geometry as tools/lab/perf/record_guard_edges.h.
    let capture = 73 + period * 3 / 4 + 16;
    let playback = 31 + period / 4 + 16 + 37;
    Trial {
        config: CONFIG,
        punch_in: FIRST,
        alignment: ExistingMaterial { capture, playback },
        sizes: vec![period as usize],
        update: None,
        displacement: capture as i64,
    }
}

fn trials() -> Vec<Trial> {
    let mut cases: Vec<_> = [64, 128, 256, 512, 1024].into_iter().map(regular).collect();
    for (at, latency, effect, shift) in [
        (CUE + 4096, 297, LatencyUpdate::Applied, 297),
        (CUE + 4096, 265, LatencyUpdate::Applied, 265),
        (FIRST + 281, 298, LatencyUpdate::Applied, 298), // old first frame
        (FIRST + 264, 264, LatencyUpdate::Applied, 264), // new first frame
        (FIRST + 265, 264, LatencyUpdate::Frozen, 281),  // new first passed
        (FIRST + 282, 298, LatencyUpdate::Frozen, 281),  // one frame accepted
        (FIRST + 4096, 297, LatencyUpdate::Frozen, 281),
        (LAST, 17, LatencyUpdate::Frozen, 281),
        (LAST, 281, LatencyUpdate::Unchanged, 281),
    ] {
        cases.push(Trial {
            update: Some((at, latency, effect)),
            displacement: shift,
            ..regular(256)
        });
    }
    for (channels, rate, playback) in [(1, 44100, 0), (2, 48000, 37), (6, 96000, 1207)] {
        for alignment in [
            ExistingMaterial {
                capture: 317,
                playback,
            },
            CaptureTime { playback },
        ] {
            let displacement = match alignment {
                ExistingMaterial { .. } => 317,
                CaptureTime { .. } => -i64::from(playback),
            };
            cases.push(Trial {
                config: Config {
                    channels,
                    rate,
                    ..CONFIG
                },
                punch_in: FIRST,
                alignment,
                displacement,
                update: None,
                sizes: vec![1, 17, 131, 256, 511, 4096, 93],
            });
        }
    }
    for (width, capture) in [(1, 0), (2, 1), (19, 17), (37, 0), (1030, 1029)] {
        cases.push(Trial {
            config: Config {
                start: FIRST - 7,
                end: Some(FIRST + width),
                ..CONFIG
            },
            alignment: ExistingMaterial {
                capture,
                playback: 512,
            },
            punch_in: FIRST,
            sizes: vec![257, 1, 3],
            update: None,
            displacement: i64::from(capture),
        });
    }
    cases
}

fn value(i: i64, length: i64, channel: usize) -> f32 {
    let level = 1. - channel as f32 / 64.;
    if i == 0 {
        level
    } else if i == length - 1 {
        -level
    } else if (1..length).contains(&i) {
        ((i * 13 + channel as i64) % 512) as f32 / 2048.
    } else {
        // Any leakage of the leading or trailing frames fails the take.
        f32::NAN
    }
}

fn compare_pcm(case: &Trial, requests: &mut String, observed: &mut String) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("aligned.wav");
    let (recorder, mut input) =
        start_aligned(&path, case.config, case.punch_in, case.alignment).unwrap();
    let (existing, mut capture, playback) = match case.alignment {
        ExistingMaterial { capture, playback } => (1, capture, playback),
        CaptureTime { playback } => (0, 0, playback),
    };
    let channels = usize::from(case.config.channels);
    let end = case.config.end.unwrap();
    let length = end - case.punch_in;
    let target = case.punch_in + case.displacement..end + case.displacement;
    let mut at = case.config.start;
    let mut calls = String::new();
    let mut count = 0;
    for (cycle, &size) in case.sizes.iter().cycle().enumerate() {
        let mut frames = size as i64;
        if let Some((when, new, result)) = case.update {
            if at == when {
                let mut status = LatencyUpdate::Unchanged;
                assert_eq!(realtime::measure(|| status = input.update_capture(new)), 0);
                assert_eq!(status, result, "{case:?}");
                capture = new;
            } else if at < when {
                frames = frames.min(when - at);
            }
        }
        // Split a transport event at the exact punch-out for a separate
        // drain check. Other blocks may straddle either selection edge.
        if at < end {
            frames = frames.min(end - at);
        }
        let mut planes = vec![vec![0.; frames as usize]; channels];
        let mut pcm = Vec::new();
        for i in 0..frames {
            for (ch, plane) in planes.iter_mut().enumerate() {
                let v = value(at + i - target.start, length, ch);
                pcm.push(v);
                plane[i as usize] = v;
            }
        }
        let slices: Vec<_> = planes.iter().map(Vec::as_slice).collect();
        let mut result = Ok(0);
        let operations = realtime::measure(|| {
            result = if cycle % 2 == 0 {
                input.push_interleaved(at, &pcm)
            } else {
                input.push_planar(at, &slices)
            };
        });
        assert_eq!(operations, 0);
        let expected = ((at + frames).min(target.end) - at.max(target.start)).max(0);
        assert_eq!(result, Ok(expected as usize), "{case:?}, at={at}");
        let offset = if expected == 0 {
            0
        } else {
            (input.input_range().start - at).max(0)
        };
        let writer = input.writer_range();
        let tail = input.pending_tail().unwrap_or(0);
        writeln!(calls, "{at} {frames} {capture}").unwrap();
        writeln!(
            observed,
            "{} {} {offset} {expected} {tail}",
            writer.start, writer.end
        )
        .unwrap();
        count += 1;
        at = (at + frames).min(target.end);
        assert_eq!(input.next_frame(), at);
        if at == end && at < target.end {
            assert_eq!(i64::from(tail), case.displacement);
        }
        if at == target.end {
            break;
        }
    }
    assert_eq!(input.remaining(), 0);
    assert_eq!(input.pending_tail(), None);
    assert_eq!(input.input_range(), target);
    let p = i64::from(playback);
    assert_eq!(input.writer_range(), target.start + p..target.end + p);
    writeln!(
        requests,
        "{} {} {end} {existing} {playback} {count}",
        case.config.rate, case.punch_in
    )
    .unwrap();
    requests.push_str(&calls);
    let take = recorder.finish().unwrap();
    assert_eq!(take.config.start, case.punch_in);
    assert_eq!(take.progress.received, length as u64);
    assert_eq!(take.progress.written, length as u64);
    let table = PassTable::read(&path).unwrap();
    assert_eq!(table, take.passes);
    assert_eq!(table.len(), 1);
    let pass = table.get(0).unwrap();
    assert!(!pass.partial);
    assert_eq!(pass.timeline, case.punch_in..end);
    assert_eq!(pass.input, pass.timeline);
    let mut file = File::open(&path).unwrap();
    let layout = WaveLayout::inspect(&mut file).unwrap();
    assert_eq!(
        layout.time_reference(&mut file).unwrap(),
        Some(case.punch_in as u64)
    );
    let mut reader = hound::WavReader::open(&path).unwrap();
    let mut recorded = reader.samples::<f32>();
    for i in 0..length {
        for ch in 0..channels {
            let x = recorded.next().unwrap().unwrap();
            assert_eq!(
                x.to_bits(),
                value(i, length, ch).to_bits(),
                "{case:?} frame {i} ch {ch}"
            );
        }
    }
    assert!(recorded.next().is_none());
}

#[test]
fn first_and_last_impulses_all_interior_samples_and_bwf_position() {
    for case in trials() {
        compare_pcm(&case, &mut String::new(), &mut String::new());
    }
}

#[test]
#[ignore = "requires this checkout's Ardour and Temporal sources, Python 3 and a C++17 compiler"]
fn compare_native_writer_windows_offsets_and_tail() {
    let mut requests = String::new();
    let mut observed = String::new();
    let cases = trials();
    for case in &cases {
        compare_pcm(case, &mut requests, &mut observed);
    }
    let mut child = Command::new("python3")
        .args(["-B", "tests/takes_alignment_reference.py"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let feed = std::thread::spawn(move || input.write_all(requests.as_bytes()));
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    feed.join().unwrap().unwrap();
    let native = String::from_utf8(output.stdout).unwrap();
    let count = observed.lines().count();
    assert_eq!(native.lines().count(), count);
    for (i, (rust, cpp)) in observed.lines().zip(native.lines()).enumerate() {
        assert_eq!(
            rust, cpp,
            "writer bounds, offset, frames and pending tail at block {i}"
        );
    }
    println!(
        "{} cases, {count} blocks matched native C++ ranges and tail",
        cases.len()
    );
}

#[test]
fn one_frame_short_or_interrupted_tail_does_not_publish() {
    let config = Config {
        start: 5,
        end: Some(31),
        ..CONFIG
    };
    let mode = ExistingMaterial {
        capture: 7,
        playback: 11,
    };
    for fault in [
        None,
        Some(InputError::Xrun),
        Some(InputError::Discontinuity),
        Some(InputError::Sample),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("incomplete.wav");
        let (recorder, mut input) = start_aligned(&path, config, 13, mode).unwrap();
        assert_eq!(input.push_interleaved(5, &[0.25; 52]), Ok(11));
        assert_eq!(input.pending_tail(), Some(7));
        assert_eq!(input.push_interleaved(31, &[0.5; 12]), Ok(6));
        assert_eq!(input.pending_tail(), Some(1));
        match fault {
            None => recorder.request_stop(),
            Some(InputError::Xrun) => input.xrun(1).unwrap(),
            Some(cause @ InputError::Discontinuity) => {
                assert_eq!(input.push_interleaved(38, &[1., -1.]), Err(cause));
            }
            Some(cause @ InputError::Sample) => {
                assert_eq!(input.push_interleaved(37, &[1., f32::NAN]), Err(cause));
            }
            _ => unreachable!(),
        }
        assert_eq!(input.pending_tail(), None);
        let failure = recorder.finish().unwrap_err();
        assert!(!path.exists());
        assert_eq!(failure.prefix_end, 30);
        assert_eq!(failure.progress.loss.map(|l| l.cause), fault);
        if let Some(loss) = failure.progress.loss {
            assert_eq!(loss.expected, 30);
        } else {
            assert_eq!(failure.error.kind(), ErrorKind::UnexpectedEof);
        }
        let saved = root.path().join("prefix.wav");
        failure.partial.unwrap().save_as(&saved).unwrap();
        let prefix = PassTable::read(saved).unwrap().get(0).unwrap();
        assert_eq!(prefix.timeline, 13..30);
        assert!(prefix.partial);
    }
}

#[test]
fn no_unreachable_start_overflow_or_automatic_long_drain() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.wav");
    let existing = ExistingMaterial {
        capture: 32,
        playback: 32,
    };
    for (config, punch, style) in [
        (
            Config {
                end: None,
                ..CONFIG
            },
            FIRST,
            existing,
        ),
        (CONFIG, CUE - 1, existing),
        (CONFIG, CUE + 31, CaptureTime { playback: 32 }),
        (CONFIG, LAST - 32, existing),
        (
            Config {
                end: Some(i64::MAX),
                ..CONFIG
            },
            FIRST,
            existing,
        ),
    ] {
        assert!(start_aligned(&path, config, punch, style).is_err());
    }
    assert_eq!(root.path().read_dir().unwrap().count(), 0);
    let config = Config {
        start: 0,
        end: Some(810),
        rate: 8000,
        ..CONFIG
    };
    let mode = ExistingMaterial {
        capture: 801,
        playback: 64,
    };
    let (recorder, mut input) = start_aligned(&path, config, 0, mode).unwrap();
    assert_eq!(input.update_capture(810), LatencyUpdate::OutOfRange);
    assert_eq!(input.push_interleaved(0, &[0.; 1620]), Ok(9));
    assert_eq!(input.remaining(), 801);
    assert_eq!(input.pending_tail(), None);
    assert_eq!(input.push_interleaved(810, &[0.; 2]), Ok(1));
    assert_eq!(input.pending_tail(), Some(800));
    recorder.abort().unwrap();
    assert!(!path.exists());
}

#[test]
fn skipped_pre_roll_still_checks_shape_timestamps_and_stop() {
    let root = tempfile::tempdir().unwrap();
    for cause in [
        InputError::Shape,
        InputError::Discontinuity,
        InputError::Stopped,
    ] {
        let path = root.path().join("test.wav");
        let (recorder, mut input) =
            start_aligned(&path, CONFIG, FIRST, regular(256).alignment).unwrap();
        assert_eq!(input.push_planar(CUE, &[&[f32::NAN], &[f32::NAN]]), Ok(0));
        let result = match cause {
            InputError::Shape => input.push_planar(CUE + 1, &[&[0.], &[]]),
            InputError::Discontinuity => input.push_interleaved(CUE, &[0., 0.]),
            _ => {
                recorder.request_stop();
                input.push_interleaved(CUE + 1, &[0., 0.])
            }
        };
        assert_eq!(result, Err(cause));
        let failure = recorder.finish().unwrap_err();
        assert!(failure.partial.is_none());
        assert!(!path.exists());
    }
}
