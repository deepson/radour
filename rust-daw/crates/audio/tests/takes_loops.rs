// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(unix, target_has_atomic = "64"))]
#[path = "support/realtime.rs"]
mod realtime;
use daw_lab_audio::capture::takes::{
    Config, InputError, PassLimits, PassTable, Punch, Recovery, recover_passes, start_punched,
};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const START: i64 = (1 << 32) + 71;
const CFG: Config = Config {
    rate: 48000,
    channels: 2,
    start: START,
    end: None,
    max_block: 65536,
    queue_frames: 130000,
};

fn punch(lead: i64, width: Option<i64>, period: Option<i64>) -> Punch {
    Punch {
        start: START + lead,
        end: width.map(|n| START + lead + n),
        repeat_every: period,
    }
}

fn value(frame: i64, channel: usize) -> f32 {
    ((frame - START) * 2 + channel as i64) as f32 / 16384. - 1.
}

// Independent frame-by-frame oracle. Values outside the punch are NaNs:
// copying any unselected pre-roll, gap or tail would invalidate the take.
fn check(window: Punch, end: i64, sizes: &[usize], hard_stop: bool) -> PassTable {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("passes.wav");
    let limit = START + end;
    let config = Config {
        end: hard_stop.then_some(limit),
        ..CFG
    };
    let (recorder, mut input) = start_punched(&path, config, window).unwrap();
    let mut at = START;
    let mut expected = Vec::new();
    for (block, &size) in sizes.iter().cycle().enumerate() {
        let n = if hard_stop || window.repeat_every.is_none() && window.end.is_some() {
            size
        } else {
            size.min((limit - at) as usize)
        };
        let mut left = vec![f32::NAN; n];
        let mut right = left.clone();
        let initial = expected.len();
        for (i, (l, r)) in left.iter_mut().zip(&mut right).enumerate() {
            let frame = at + i as i64;
            let within = window.repeat_every.map_or(frame, |period| {
                window.start + (frame - window.start).rem_euclid(period)
            });
            if frame >= window.start && frame < limit && window.end.is_none_or(|out| within < out) {
                *l = value(frame, 0);
                *r = value(frame, 1);
                expected.push(frame);
            }
        }
        let interleaved: Vec<f32> = left
            .iter()
            .zip(&right)
            .flat_map(|(&l, &r)| [l, r])
            .collect();
        let mut result = Ok(0);
        let operations = realtime::measure(|| {
            result = if block % 2 == 0 {
                input.push_planar(at, &[&left, &right])
            } else {
                input.push_interleaved(at, &interleaved)
            };
        });
        assert_eq!(operations, 0);
        assert_eq!(result, Ok(expected.len() - initial));
        at = (at + n as i64).min(limit);
        assert_eq!(input.next_frame(), at);
        if at == limit {
            break;
        }
    }
    recorder.request_stop();
    assert_eq!(
        input.push_interleaved(at, &[1., 2.]),
        Err(InputError::Stopped)
    );
    let take = recorder.finish().unwrap();
    assert_eq!(take.progress.received, end as u64);
    assert_eq!(take.progress.written, expected.len() as u64);
    let bytes = fs::read(&path).unwrap();
    let at = bytes.windows(4).position(|k| k == b"bext").unwrap() + 346;
    assert_eq!(&bytes[at..at + 8], window.start.to_le_bytes());
    let table = PassTable::read(&path).unwrap();
    assert_eq!(take.passes, table);
    assert_eq!(table.punch(), window);
    assert!(!table.is_empty());
    assert_eq!(table.get(table.len()), None);
    let mut all = hound::WavReader::open(&path).unwrap();
    let mut samples = all.samples::<f32>();
    let mut cursor = 0;
    for (index, pass) in table.iter().enumerate() {
        assert_eq!(pass.index, index as u64);
        assert_eq!(pass.source.start, cursor);
        assert_eq!(pass.timeline.start, window.start);
        assert_eq!(
            pass.input.start,
            window.start + window.repeat_every.unwrap_or(0) * index as i64
        );
        assert_eq!(
            pass.input.end - pass.input.start,
            (pass.source.end - pass.source.start) as i64
        );
        assert_eq!(
            pass.timeline.end - pass.timeline.start,
            pass.input.end - pass.input.start
        );
        for (offset, frame) in pass.source.clone().zip(pass.input) {
            assert_eq!(frame, expected[offset as usize]);
            for channel in 0..2 {
                assert_eq!(
                    samples.next().unwrap().unwrap().to_bits(),
                    value(frame, channel).to_bits()
                );
            }
        }
        cursor = pass.source.end;
    }
    assert!(samples.next().is_none());
    assert_eq!(cursor, table.frames());
    assert_eq!(cursor, expected.len() as u64);
    table
}

#[test]
fn one_edge_both_edges_pre_roll_and_punch_out_inside_callback() {
    check(punch(221, None, None), 4097, &[128, 7, 193], false);
    check(punch(0, Some(511), None), 511, &[128], false);
    check(punch(31, Some(17), None), 48, &[512], false);
    check(punch(137, Some(1001), None), 1138, &[128, 256, 7], false);
}

#[test]
fn four_and_a_half_passes_and_a_manual_stop_between_windows() {
    let window = punch(113, Some(1000), Some(1307));
    for hard_stop in [true, false] {
        let table = check(
            window,
            113 + 4 * 1307 + 500,
            &[1, 32, 513, 128, 4096],
            hard_stop,
        );
        assert_eq!((table.len(), table.frames()), (5, 4500));
        assert!(table.get(4).unwrap().partial);
        assert_eq!(table.get(4).unwrap().source, 4000..4500);
        assert_eq!(table.get(4).unwrap().timeline, START + 113..START + 613);
    }
    let table = check(window, 113 + 3 * 1307 + 1100, &[63, 19, 128], false);
    assert_eq!(table.len(), 4);
    assert!(!table.iter().next_back().unwrap().partial);
}

#[test]
fn one_hundred_odd_laps_and_sixty_five_thousand_in_one_callback() {
    let a = check(
        punch(17, Some(1001), Some(1001)),
        17 + 100 * 1001,
        &[128],
        true,
    );
    assert_eq!((a.len(), a.frames()), (100, 100100));
    let b = check(punch(0, Some(1), Some(1)), 65536, &[65536], false);
    assert_eq!(b.len(), 65536);
    let c = check(punch(13, Some(3), Some(7)), 213, &[1024], true);
    assert_eq!((c.len(), c.frames()), (29, 87));
}

#[test]
fn empty_or_invalid_window_cannot_publish_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("none.wav");
    for window in [
        punch(-1, Some(4), None),
        punch(10, None, Some(2)),
        punch(0, Some(0), None),
        punch(0, Some(4), Some(3)),
        punch(10, Some(5), Some(-1)),
    ] {
        assert_eq!(
            start_punched(&path, CFG, window).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
    }
    let (recorder, mut input) = start_punched(&path, CFG, punch(100, None, None)).unwrap();
    assert_eq!(input.push_interleaved(START, &[f32::NAN; 200]), Ok(0));
    assert_eq!(
        recorder.finish().unwrap_err().error.kind(),
        ErrorKind::UnexpectedEof
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn a_bad_sample_in_a_later_lap_rejects_the_whole_new_block() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("never.wav");
    let window = punch(2, Some(3), Some(5));
    let (recorder, mut input) = start_punched(&path, CFG, window).unwrap();
    assert_eq!(input.push_interleaved(START, &[0.; 12]), Ok(3));
    let mut block = [1.; 24];
    block[2 * 8 + 1] = f32::NAN; // frame 14, final selected frame of the third pass
    assert_eq!(
        input.push_interleaved(START + 6, &block),
        Err(InputError::Sample)
    );
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.progress.loss.unwrap().expected, START + 6);
    assert_eq!(failure.prefix_end, START + 5);
    assert_eq!(failure.progress.written, 3);
    let partial = failure.partial.unwrap();
    assert_eq!(partial.passes().len(), 1);
    let saved = dir.path().join("first.wav");
    partial.save_as(&saved).unwrap();
    assert_eq!(PassTable::read(&saved).unwrap(), partial.passes());
    assert!(!path.exists());
    let mut bytes = fs::read(&saved).unwrap();
    let marker = bytes.windows(4).position(|k| k == b"rdtk").unwrap();
    bytes[marker + 40] ^= 16; // mutate the repeated period
    fs::write(&saved, bytes).unwrap();
    assert!(PassTable::read(&saved).is_err());
}

fn pending(dir: &Path) -> PathBuf {
    dir.read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "partial"))
        .unwrap()
}

#[test]
fn recover_checkpoint_after_process_exit_and_fall_back_on_a_damaged_tail() {
    const CHILD: &str = "RADOUR_TAKES_EXIT_TEST";
    if let Some(marker) = std::env::var_os(CHILD) {
        let root = std::env::current_dir().unwrap();
        assert_eq!(root, PathBuf::from(marker));
        assert_eq!(fs::read("test-marker").unwrap(), b"private");
        let (recorder, mut input) = start_punched(
            "unfinished.wav",
            Config {
                rate: 8000,
                channels: 1,
                max_block: 2000,
                queue_frames: 4096,
                ..CFG
            },
            punch(0, Some(1001), Some(1001)),
        )
        .unwrap();
        for (n, v) in [(2000, 0.5), (2000, -0.75), (17, 0.25)] {
            let at = input.next_frame();
            input.push_interleaved(at, &vec![v; n]).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while recorder.progress().written != (input.next_frame() - START) as u64 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(Recovery::open_pending(pending(&root)).is_err());
        // Terminate only this test subprocess, without running destructors.
        std::process::exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("test-marker"), b"private").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "recover_checkpoint_after_process_exit_and_fall_back_on_a_damaged_tail",
        ])
        .env(CHILD, &root)
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!root.join("unfinished.wav").exists());
    let fragment = pending(&root);
    let recovery = Recovery::open_pending(&fragment).unwrap();
    assert_eq!(recovery.frames(), 4000); // 17 subsequent frames have no receipt
    let dest = root.join("rescued.wav");
    // The earlier checkpoint would fit. A limit must refuse the job
    // instead of silently publishing fewer passes than the latest receipt.
    let limits = PassLimits {
        max_passes: 2,
        ..PassLimits::default()
    };
    assert_eq!(
        recover_passes(&fragment, &dest, limits).unwrap_err().kind(),
        ErrorKind::FileTooLarge
    );
    assert!(!dest.exists());
    recovery.save_as(&dest).unwrap();
    let table = PassTable::read(&dest).unwrap();
    assert_eq!(table.len(), 4);
    assert_eq!(table.get(3).unwrap().source, 3003..4000);
    let mut reader = hound::WavReader::open(&dest).unwrap();
    for (i, x) in reader.samples::<f32>().enumerate() {
        assert_eq!(x.unwrap(), if i < 2000 { 0.5 } else { -0.75 });
    }
    let mut bytes = fs::read(&fragment).unwrap();
    let data = bytes.len() - 4017 * 4;
    bytes[data + 3000 * 4] ^= 1;
    fs::write(&fragment, &bytes).unwrap();
    let earlier = Recovery::open_pending(&fragment).unwrap();
    assert_eq!(earlier.frames(), 2000);
    let earlier_copy = recover_passes(&fragment, root.join("earlier.wav"), limits).unwrap();
    assert_eq!(earlier_copy.passes, earlier.passes());
    bytes[data + 1000 * 4] ^= 1;
    fs::write(&fragment, bytes).unwrap();
    assert!(Recovery::open_pending(&fragment).is_err());
    assert!(PassTable::read(&fragment).is_err());
    let refused = root.join("invalid.wav");
    assert!(recover_passes(&fragment, &refused, limits).is_err());
    assert!(!refused.exists());
}

#[test]
fn clipping_at_the_last_representable_frame_cannot_wrap_the_next_pass() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("max.wav");
    let config = Config {
        start: i64::MAX - 10,
        end: Some(i64::MAX),
        ..CFG
    };
    let window = Punch {
        start: i64::MAX - 8,
        end: Some(i64::MAX - 5),
        repeat_every: Some(4),
    };
    let (recorder, mut input) = start_punched(&path, config, window).unwrap();
    assert_eq!(input.push_interleaved(config.start, &[0.; 24]), Ok(6));
    assert_eq!(input.next_frame(), i64::MAX);
    let take = recorder.finish().unwrap();
    assert_eq!(take.passes, PassTable::read(&path).unwrap());
    assert_eq!(
        take.passes.get(1).unwrap().input,
        i64::MAX - 4..i64::MAX - 1
    );
    assert_eq!(take.passes.get(u64::MAX), None);
}
