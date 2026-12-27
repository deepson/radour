// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(unix, target_has_atomic = "64"))]
#[path = "support/realtime.rs"]
mod realtime;

use daw_lab_audio::{
    capture::takes::{Config, InputError, Loss, start},
    wave::{Encoding, WaveLayout},
};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::symlink,
    path::Path,
    thread,
    time::{Duration, Instant},
};

const START: i64 = (1 << 32) + 171;
const CONFIG: Config = Config {
    channels: 2,
    rate: 48000,
    start: START,
    end: None,
    max_block: 521,
    queue_frames: 1027,
};

fn signal(frame: usize, channel: usize) -> f32 {
    match frame % 1031 {
        0 => 1.,
        1 => -0.,
        2 => f32::from_bits(1),
        _ => ((frame * 71 + channel * 113) % 65536) as f32 / 16384. - 2.,
    }
}

fn verify(path: &Path, config: Config, n: usize) {
    let bytes = fs::read(path).unwrap();
    let bext = bytes.windows(4).position(|w| w == b"bext").unwrap();
    assert_eq!(&bytes[bext + 4..bext + 8], 602u32.to_le_bytes());
    assert_eq!(&bytes[bext + 346..bext + 354], config.start.to_le_bytes());
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8,
        bytes.len()
    );

    let mut wav = hound::WavReader::open(path).unwrap();
    assert_eq!(wav.spec().channels, config.channels);
    assert_eq!(wav.spec().sample_rate, config.rate);
    assert_eq!(wav.duration(), n as u32);
    let mut values = wav.samples::<f32>();
    for frame in 0..n {
        for channel in 0..usize::from(config.channels) {
            assert_eq!(
                values.next().unwrap().unwrap().to_bits(),
                signal(frame, channel).to_bits(),
                "frame {frame}, channel {channel}"
            );
        }
    }
    assert!(values.next().is_none());

    // The offline reader must also retain the physical channel ordinals.
    let mut file = File::open(path).unwrap();
    let layout = WaveLayout::inspect(&mut file).unwrap();
    assert_eq!(layout.encoding(), Encoding::F32);
    assert_eq!(layout.frames(), n as u64);
    let mut scratch = vec![0; layout.scratch_bytes(137).unwrap()];
    for channel in 0..config.channels {
        let mut block = [0.; 137];
        for at in (0..n).step_by(block.len()) {
            let count = (n - at).min(block.len());
            layout
                .read_channel(
                    &mut file,
                    channel,
                    at as u64,
                    &mut block[..count],
                    &mut scratch,
                )
                .unwrap();
            for (i, sample) in block.iter().take(count).enumerate() {
                assert_eq!(
                    sample.to_bits(),
                    signal(at + i, usize::from(channel)).to_bits()
                );
            }
        }
    }
}

#[test]
fn every_sample_round_trips_across_wraps_block_changes_and_exact_stop_without_rt_allocations() {
    let dir = tempfile::tempdir().unwrap();
    for (channels, rate) in [
        (1, 44100),
        (2, 48000),
        (6, 96000),
        (8, 192000),
        (64, 384000),
    ] {
        let n = if channels == 64 { 4099 } else { 65539 };
        let path = dir.path().join(format!("{channels}.wav"));
        let config = Config {
            channels,
            rate,
            end: Some(START + n as i64),
            ..CONFIG
        };
        let (recorder, mut input) = start(&path, config).unwrap();
        let mut at = 0;
        for (index, size) in [1, 7, 64, 511, 13, 521, 129]
            .into_iter()
            .cycle()
            .enumerate()
        {
            let data: Vec<Vec<f32>> = (0..usize::from(channels))
                .map(|c| {
                    (at..at + size)
                        .map(|f| if f < n { signal(f, c) } else { f32::NAN })
                        .collect()
                })
                .collect();
            let planes: Vec<_> = data.iter().map(Vec::as_slice).collect();
            let interleaved: Vec<f32> = (0..size)
                .flat_map(|i| planes.iter().map(move |p| p[i]))
                .collect();
            // The test generator has no device clock. Pace it outside the callback.
            let deadline = Instant::now() + Duration::from_secs(10);
            while input.free_frames() < size {
                assert!(Instant::now() < deadline && !recorder.progress().stopping);
                thread::sleep(Duration::from_micros(100));
            }
            let mut result = Ok(0);
            let operations = realtime::measure(|| {
                let position = START + at as i64;
                result = if index % 2 == 0 {
                    input.push_planar(position, &planes)
                } else {
                    input.push_interleaved(position, &interleaved)
                };
            });
            assert_eq!(operations, 0);
            let expected = size.min(n - at);
            assert_eq!(result, Ok(expected));
            at += expected;
            if at == n {
                assert!(expected < size);
                break;
            }
        }
        assert!(recorder.progress().stopping);
        assert_eq!(
            input.push_interleaved(START + n as i64, &[1.]),
            Err(InputError::Stopped)
        );
        drop(input);
        assert!(!path.exists());
        let take = recorder.finish().unwrap();
        assert_eq!(take.config, config);
        assert_eq!(
            (take.progress.accepted, take.progress.written),
            (n as u64, n as u64)
        );
        assert!(take.progress.high_water <= config.queue_frames);
        assert!(!take.progress.io_failed && take.progress.loss.is_none());
        verify(&take.path, config, n);
    }
}

#[test]
fn malformed_block_gap_duplicate_and_driver_fault_latch_once_without_allocator_activity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken.wav");
    let at = START + 2;
    let prefix = [0.25, -0.5, 1.5, -0.];
    for (case, expected, frames, observed) in [
        (0, InputError::Shape, 1, at),
        (1, InputError::Shape, 2, at),
        (2, InputError::Shape, 0, at),
        (3, InputError::Shape, 1, at),
        (4, InputError::Shape, 522, at),
        (5, InputError::Sample, 2, at),
        (6, InputError::Sample, 1, at),
        (7, InputError::Sample, 1, at),
        (8, InputError::Discontinuity, 2, at + 73),
        (9, InputError::Discontinuity, 2, at - 2),
        (10, InputError::Xrun, 128, at),
    ] {
        let (recorder, mut input) = start(&path, CONFIG).unwrap();
        assert_eq!(input.push_interleaved(START, &prefix), Ok(2));
        let operations = realtime::measure(|| {
            let result = match case {
                0 => input.push_planar(at, &[&[0.]]),
                1 => input.push_planar(at, &[&[1., 2.], &[0.]]),
                2 => input.push_interleaved(at, &[]),
                3 => input.push_interleaved(at, &[1., 2., 3.]),
                4 => input.push_interleaved(at, &[0.; 1044]),
                5 => input.push_planar(at, &[&[0., 1.], &[1., f32::NAN]]),
                6 => input.push_interleaved(at, &[0., f32::INFINITY]),
                7 => input.push_planar(at, &[&[0.], &[-32.01]]),
                8 | 9 => input.push_interleaved(observed, &prefix),
                _ => {
                    assert!(input.xrun(frames).is_ok());
                    Ok(0)
                }
            };
            if case < 10 {
                assert_eq!(result, Err(expected));
            }
            assert_eq!(
                input.push_interleaved(at, &prefix),
                Err(InputError::Stopped)
            );
        });
        assert_eq!(operations, 0);
        let failure = recorder.finish().unwrap_err();
        assert!(!path.exists());
        assert_eq!(
            failure.progress.loss,
            Some(Loss {
                cause: expected,
                expected: at,
                observed,
                frames
            })
        );
        assert_eq!(failure.prefix_end, at);
        let partial = failure.partial.unwrap();
        assert_eq!(partial.frames(), 2);
        let actual: Vec<_> = hound::WavReader::open(partial.path())
            .unwrap()
            .samples::<f32>()
            .map(|x| x.unwrap().to_bits())
            .collect();
        assert_eq!(actual, prefix.map(f32::to_bits));
    }
}

#[test]
fn stop_dropout_early_end_empty_abort_and_implicit_drop_have_distinct_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stop.wav");
    let (recorder, mut input) = start(&path, CONFIG).unwrap();
    input.push_interleaved(START, &[1., 0.]).unwrap();
    recorder.abort().unwrap();
    assert_eq!(
        input.push_interleaved(START + 1, &[1., 0.]),
        Err(InputError::Stopped)
    );
    let (recorder, mut input) = start(&path, CONFIG).unwrap();
    input.push_interleaved(START, &[0., 1.]).unwrap();
    drop(recorder);
    let (recorder, _input) = start(&path, CONFIG).unwrap();
    assert_eq!(
        recorder.finish().unwrap_err().error.kind(),
        ErrorKind::UnexpectedEof
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);

    let (recorder, mut input) = start(&path, CONFIG).unwrap();
    input.push_interleaved(START, &[1., 0.]).unwrap();
    drop(input);
    let failure = recorder.finish().unwrap_err();
    assert_eq!(
        failure.progress.loss.unwrap().cause,
        InputError::Disconnected
    );
    assert_eq!(failure.partial.unwrap().frames(), 1);
    let (recorder, mut input) = start(
        &path,
        Config {
            end: Some(START + 4),
            ..CONFIG
        },
    )
    .unwrap();
    input.push_interleaved(START, &[0., 1.]).unwrap();
    recorder.request_stop();
    assert_eq!(
        recorder.finish().unwrap_err().error.kind(),
        ErrorKind::UnexpectedEof
    );
    assert!(!path.exists());

    let (recorder, mut input) = start(&path, CONFIG).unwrap();
    input.push_interleaved(START, &[1., 0.]).unwrap();
    recorder.request_stop();
    recorder.request_stop();
    assert_eq!(
        input.push_interleaved(START + 1, &[2., 0.]),
        Err(InputError::Stopped)
    );
    drop(input);
    assert_eq!(recorder.finish().unwrap().progress.written, 1);
    assert_eq!(hound::WavReader::open(path).unwrap().duration(), 1);
}

#[test]
fn existing_files_and_late_collisions_are_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collision.wav");
    let (recorder, mut input) = start(&path, CONFIG).unwrap();
    input.push_interleaved(START, &[1., 0.]).unwrap();
    fs::write(&path, b"saved take").unwrap();
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.error.kind(), ErrorKind::AlreadyExists);
    assert!(failure.progress.io_failed);
    let recovery = failure.partial.unwrap();
    assert!(start(&path, CONFIG).is_err());
    assert!(recovery.save_as(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"saved take");
    let dangling = dir.path().join("dangling.wav");
    symlink("missing.wav", &dangling).unwrap();
    assert!(start(&dangling, CONFIG).is_err());
    assert!(recovery.save_as(&dangling).is_err());
    assert!(!dir.path().join("missing.wav").exists());
    let saved = dir.path().join("separate.wav");
    recovery.save_as(&saved).unwrap();
    assert_eq!(hound::WavReader::open(saved).unwrap().duration(), 1);
}

#[test]
fn bad_configurations_do_not_create_files_and_timeline_overflow_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invalid.wav");
    for config in [
        Config {
            channels: 0,
            ..CONFIG
        },
        Config {
            channels: 65,
            ..CONFIG
        },
        Config {
            rate: 7999,
            ..CONFIG
        },
        Config {
            rate: 384001,
            ..CONFIG
        },
        Config {
            start: -1,
            ..CONFIG
        },
        Config {
            end: Some(START),
            ..CONFIG
        },
        Config {
            max_block: 0,
            ..CONFIG
        },
        Config {
            max_block: 65537,
            queue_frames: 65537,
            ..CONFIG
        },
        Config {
            queue_frames: 520,
            ..CONFIG
        },
        Config {
            queue_frames: usize::MAX,
            ..CONFIG
        },
    ] {
        assert_eq!(
            start(&path, config).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
    }
    let (recorder, mut input) = start(
        &path,
        Config {
            start: i64::MAX - 1,
            ..CONFIG
        },
    )
    .unwrap();
    assert_eq!(
        input.push_interleaved(i64::MAX - 1, &[0.; 4]),
        Err(InputError::Discontinuity)
    );
    assert!(recorder.finish().is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn six_channel_direct_trim_rejects_neither_skipped_garbage_nor_real_silence() {
    use daw_lab_audio::capture::takes::{Alignment, start_aligned};
    let root = tempfile::tempdir().unwrap();
    let config = Config {
        channels: 6,
        max_block: 1024,
        queue_frames: 1024,
        end: Some(START + 1029),
        ..CONFIG
    };
    let dest = root.path().join("direct.wav");
    let (recorder, mut input) = start_aligned(
        &dest,
        config,
        START + 17,
        Alignment::ExistingMaterial {
            capture: 3,
            playback: 9,
        },
    )
    .unwrap();
    let mut pcm = [f32::NAN; 2048 * 6];
    for (index, row) in pcm.as_chunks_mut::<6>().0.iter_mut().enumerate() {
        if (20..1032).contains(&index) {
            for (port, sample) in row.iter_mut().enumerate() {
                *sample = if port == 5 { 0. } else { signal(index, port) };
            }
        }
    }
    let ops = realtime::measure(|| {
        assert_eq!(input.push_interleaved(START, &pcm[..1024 * 6]), Ok(1004));
        assert_eq!(
            input.push_interleaved(START + 1024, &pcm[1024 * 6..]),
            Ok(8)
        );
    });
    assert_eq!(ops, 0);
    assert_eq!(recorder.finish().unwrap().progress.written, 1012);
    let mut reader = hound::WavReader::open(dest).unwrap();
    let mut data = reader.samples::<f32>();
    for &expected in &pcm[20 * 6..1032 * 6] {
        assert_eq!(data.next().unwrap().unwrap().to_bits(), expected.to_bits());
    }
    assert!(data.next().is_none());
}

#[test]
fn absent_empty_or_short_last_plane_and_bad_interleaved_tail_keep_only_the_common_prefix() {
    use daw_lab_audio::capture::takes::{Punch, Recovery, start_punched};
    let root = tempfile::tempdir().unwrap();
    let config = Config {
        channels: 6,
        max_block: 1024,
        queue_frames: 2048,
        ..CONFIG
    };
    let block = [0.25; 1024];
    let mut bad = [0.5; 6 * 1024];
    bad[6 * 1024 - 1] = f32::NAN;
    for case in 0..5 {
        let path = root.path().join(format!("case-{case}.wav"));
        let (recorder, mut input) = start_punched(
            &path,
            config,
            Punch {
                start: START,
                end: None,
                repeat_every: None,
            },
        )
        .unwrap();
        let at = START + 1024;
        let mut planes: [&[f32]; 6] = [&block[..]; 6];
        let ops = realtime::measure(|| {
            assert_eq!(input.push_planar(START, &planes), Ok(1024));
            let (rejected, cause) = match case {
                0 => (input.push_planar(at, &planes[..5]), InputError::Shape),
                1 => {
                    planes[5] = &[];
                    (input.push_planar(at, &planes), InputError::Shape)
                }
                2 => {
                    planes[5] = &block[..1023];
                    (input.push_planar(at, &planes), InputError::Shape)
                }
                3 => (
                    input.push_planar(at - 1, &planes),
                    InputError::Discontinuity,
                ),
                _ => (input.push_interleaved(at, &bad), InputError::Sample),
            };
            assert_eq!(rejected, Err(cause));
            assert_eq!(
                input.push_planar(at, &[&block[..]; 6]),
                Err(InputError::Stopped)
            );
        });
        assert_eq!(ops, 0);
        let failed = recorder.finish().unwrap_err();
        assert_eq!(failed.prefix_end, at);
        assert_eq!(failed.progress.accepted, 1024);
        assert_eq!(failed.progress.written, 1024);
        assert!(!path.exists());
        let source = failed.partial.unwrap();
        let reopened = Recovery::open_pending(source.path()).unwrap();
        assert_eq!(reopened.frames(), 1024);
        let copy = root.path().join(format!("copy-{case}.wav"));
        reopened.save_as(&copy).unwrap();
        let mut reader = hound::WavReader::open(copy).unwrap();
        assert_eq!(reader.duration(), 1024);
        assert!(reader.samples::<f32>().all(|x| x.unwrap() == 0.25));
    }
}
