// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(unix, target_has_atomic = "64"))]
#[path = "support/realtime.rs"]
mod realtime;

use daw_lab_audio::{
    capture::takes::{
        Config, InputError, PassTable,
        group::{self, ArmSet, GroupFailure, Manifest, Track},
    },
    wave::{Encoding, WaveLayout},
};
use std::{
    fs::{self, File},
    io::ErrorKind,
    path::Path,
};

fn track(id: &str, channels: &[u16]) -> Track {
    Track {
        id: id.into(),
        inputs: channels.to_vec(),
        armed: false,
        record_safe: false,
    }
}

fn config(width: u16, frames: Option<i64>) -> Config {
    Config {
        rate: 48000,
        channels: width,
        start: 34567,
        end: frames.map(|len| 34567 + len),
        max_block: 4096,
        queue_frames: 16384,
    }
}

fn selection() -> ArmSet {
    let tracks = vec![
        track("protected", &[1, 2]),
        track("../непосредственный вход", &[4]),
        track("idle", &[3]),
        track("pair", &[5, 0]),
        track("copy", &[4, 6, 7]),
    ];
    let mut arm = ArmSet::new(8, tracks).unwrap();
    arm.set_record_safe("protected", true).unwrap();
    let report = arm
        .arm_group(
            &["copy", "pair", "protected", "../непосредственный вход"],
            true,
        )
        .unwrap();
    assert_eq!(report.protected, ["protected"]);
    assert_eq!(report.changed, ["copy", "pair", "../непосредственный вход"]);
    arm
}

#[test]
fn single_and_group_arm_obey_record_safe_and_reject_invalid_edits_atomically() {
    let mut arm = selection();
    let original = arm.clone();
    assert_eq!(
        arm.set_armed("protected", true).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        arm.set_record_safe("pair", true).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        arm.arm_group(&["idle", "missing"], true)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert!(arm.arm_group(&["pair", "pair"], false).is_err());
    assert!(arm.arm_group(&[], true).is_err());
    assert_eq!(arm, original);
    let unchanged = arm.arm_group(&["pair", "protected"], true).unwrap();
    assert!(unchanged.changed.is_empty());
    assert_eq!(unchanged.protected, ["protected"]);
    let off = arm
        .arm_group(&["pair", "idle", "protected"], false)
        .unwrap();
    assert_eq!(off.changed, ["pair"]);
    assert_eq!(off.protected, ["protected"]);
    arm.set_record_safe("pair", true).unwrap();
    arm.set_record_safe("protected", false).unwrap();
    arm.set_armed("protected", true).unwrap();
    assert!(arm.tracks()[0].armed);
    assert!(arm.tracks()[3].record_safe);

    let all: Vec<_> = (0..64).collect();
    let mut arm = ArmSet::new(64, vec![track("all", &all), track("extra", &[0])]).unwrap();
    let before = arm.clone();
    assert!(arm.arm_group(&["all", "extra"], true).is_err());
    assert_eq!(arm, before);
    arm.set_armed("all", true).unwrap();
    assert!(arm.set_armed("extra", true).is_err());
    assert!(arm.tracks()[0].armed);
    assert!(!arm.tracks()[1].armed);
}

#[test]
fn invalid_restored_state_or_bus_never_starts_a_take() {
    let mut bad = track("both", &[0]);
    bad.armed = true;
    bad.record_safe = true;
    for tracks in [
        vec![bad],
        vec![],
        vec![track("", &[0])],
        vec![track(" \n", &[0])],
        vec![track("dup", &[1]), track("dup", &[0])],
        vec![track("none", &[])],
        vec![track("twice", &[0, 0])],
        vec![track("missing", &[2])],
        (0..65).map(|id| track(&id.to_string(), &[0])).collect(),
    ] {
        assert!(ArmSet::new(2, tracks).is_err());
    }
    assert!(ArmSet::new(65, vec![track("one", &[0])]).is_err());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("take");
    let empty = ArmSet::new(2, vec![track("one", &[1])]).unwrap();
    assert!(group::start(&dest, config(2, None), &empty).is_err());
    assert!(group::start(&dest, config(6, None), &selection()).is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

fn check_pcm(path: &Path, config: Config, width: u16, expected: &[f32]) {
    let mut file = File::open(path).unwrap();
    let layout = WaveLayout::inspect(&mut file).unwrap();
    assert_eq!(layout.encoding(), Encoding::F32);
    assert_eq!(layout.channels(), width);
    assert_eq!(layout.rate(), config.rate);
    assert_eq!(
        layout.time_reference(&mut file).unwrap(),
        Some(config.start as u64)
    );
    assert_eq!(layout.frames() * u64::from(width), expected.len() as u64);
    let mut saved = vec![0.; expected.len()];
    let mut scratch = vec![0; expected.len() * 4];
    layout
        .read_interleaved(&mut file, 0, &mut saved, &mut scratch)
        .unwrap();
    assert!(
        saved
            .iter()
            .zip(expected)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
}

fn sample(frame: usize, port: u16) -> f32 {
    if (1..=3).contains(&port) {
        f32::NAN // unarmed and safe track inputs must not enter the queue
    } else if port == 0 && frame == 0 {
        -0.
    } else {
        (frame * 8 + usize::from(port)) as f32 / 65536.
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn variable_physical_bus_packs_only_armed_channels_on_the_same_clock() {
    let arm = selection();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("group");
    let config = config(8, Some(12013));
    let (recorder, mut input) = group::start(&path, config, &arm).unwrap();
    let mut frames = 0;
    for (index, n) in [17, 4096, 1, 3131, 1024, 4096].into_iter().enumerate() {
        let planes: [Vec<f32>; 8] = std::array::from_fn(|port| {
            (frames..frames + n)
                .map(|frame| sample(frame, port as u16))
                .collect()
        });
        let borrowed = planes.each_ref().map(Vec::as_slice);
        let mixed: Vec<_> = (frames..frames + n)
            .flat_map(|frame| (0..8).map(move |port| sample(frame, port)))
            .collect();
        let at = config.start + frames as i64;
        let used = n.min(12013 - frames);
        let ops = realtime::measure(|| {
            let count = if index % 2 == 0 {
                input.push_planar(at, &borrowed)
            } else {
                input.push_interleaved(at, &mixed)
            };
            assert_eq!(count, Ok(used));
        });
        assert_eq!(ops, 0);
        frames += used;
        assert_eq!(input.next_frame(), config.start + frames as i64);
        assert!(!path.exists());
    }
    assert_eq!(frames, 12013);
    assert_eq!(
        input.push_planar(input.next_frame(), &[]),
        Err(InputError::Stopped)
    );
    let take = recorder.finish().unwrap();
    assert_eq!(take.progress.accepted, 12013);
    assert_eq!(take.progress.written, 12013);
    assert_eq!(take.path, path);
    let manifest = Manifest::read(&path).unwrap();
    assert_eq!(manifest, take.manifest);
    assert_eq!(manifest.arming().unwrap(), arm);
    assert_eq!(manifest.frames, 12013);
    assert_eq!(manifest.start, config.start);
    assert_eq!(manifest.files.len(), 3);
    for (file, i) in manifest.files.iter().zip([1, 3, 4]) {
        let selected = &arm.tracks()[i];
        assert_eq!(file.id, selected.id);
        assert_eq!(file.name, format!("track-{:04}.wav", i + 1));
        let expected: Vec<_> = (0..frames)
            .flat_map(|frame| selected.inputs.iter().map(move |&port| sample(frame, port)))
            .collect();
        check_pcm(
            &path.join(&file.name),
            config,
            selected.inputs.len() as u16,
            &expected,
        );
    }
    assert_eq!(path.read_dir().unwrap().count(), 4);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn manual_stop_publishes_all_sixty_four_destinations_and_never_uses_ids_as_paths() {
    let tracks = (0..64)
        .map(|id| Track {
            armed: true,
            ..track(&format!("/outside/{id}"), &[id % 2])
        })
        .collect();
    let arm = ArmSet::new(2, tracks).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("all");
    let config = config(2, None);
    let (recorder, mut input) = group::start(&path, config, &arm).unwrap();
    let left = [1., 0.125, -0.];
    let right = [-1., -0.125, 0.];
    input.push_planar(config.start, &[&left, &right]).unwrap();
    recorder.request_stop();
    assert!(recorder.progress().stopping);
    drop(input);
    let take = recorder.finish().unwrap();
    assert_eq!(take.manifest.files.len(), 64);
    for (i, file) in take.manifest.files.iter().enumerate() {
        check_pcm(
            &path.join(&file.name),
            config,
            1,
            if i % 2 == 0 { &left } else { &right },
        );
    }
    assert_eq!(path.read_dir().unwrap().count(), 65);
    assert!(group::start(&path, config, &arm).is_err());
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn damaged_manifest_extra_file_symlink_or_torn_pcm_invalidates_the_whole_set() {
    let arm = selection();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("set");
    let config = config(8, Some(1));
    let (recorder, mut input) = group::start(&path, config, &arm).unwrap();
    input.push_interleaved(config.start, &[0.5; 8]).unwrap();
    let take = recorder.finish().unwrap();
    let manifest = path.join("manifest.json");
    let mut damaged = take.manifest.clone();
    damaged.tracks[0].record_safe = false;
    fs::write(&manifest, serde_json::to_vec(&damaged).unwrap()).unwrap();
    assert!(Manifest::read(&path).is_err());
    fs::write(&manifest, serde_json::to_vec(&take.manifest).unwrap()).unwrap();
    let extra = path.join("track-0001.wav");
    fs::write(&extra, b"").unwrap();
    assert!(Manifest::read(&path).is_err());
    fs::remove_file(extra).unwrap();
    let last = path.join(&take.manifest.files[2].name);
    let other = dir.path().join("outside");
    fs::rename(&last, &other).unwrap();
    std::os::unix::fs::symlink(&other, &last).unwrap();
    assert!(Manifest::read(&path).is_err());
    fs::remove_file(&last).unwrap();
    fs::rename(&other, &last).unwrap();
    let mut bytes = fs::read(&last).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&last, &bytes).unwrap();
    assert!(Manifest::read(&path).is_err());
    bytes.pop();
    fs::write(&last, &bytes).unwrap();
    assert!(Manifest::read(&path).is_err());
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn late_destination_collision_leaves_a_complete_retryable_spool() {
    let arm = selection();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("set");
    let config = config(8, Some(1));
    let (recorder, mut input) = group::start(&path, config, &arm).unwrap();
    input.push_interleaved(config.start, &[0.25; 8]).unwrap();
    fs::create_dir(&path).unwrap();
    let GroupFailure::Publication(failure) = recorder.finish().unwrap_err() else {
        panic!("lost completed group")
    };
    assert_eq!(failure.error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(failure.progress.written, 1);
    assert!(failure.retry(&path).is_err());
    assert_eq!(path.read_dir().unwrap().count(), 0);
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    let spool = failure.directory();
    assert!(spool.join("plan.json").is_file());
    let source = spool.join("capture.wav");
    let before = fs::read(&source).unwrap();
    let retry = dir.path().join("retry");
    let take = failure.retry(&retry).unwrap();
    assert_eq!(Manifest::read(&retry).unwrap(), take.manifest);
    assert_eq!(fs::read(&source).unwrap(), before);
    check_pcm(&source, config, 6, &[0.25; 6]);

    // A replacement may be a valid take with the exact same timing
    // and width. A retry is still bound to the original PCM.
    let replacement = dir.path().join("another");
    let (other, mut other_input) = group::start(&replacement, config, &arm).unwrap();
    other_input
        .push_interleaved(config.start, &[0.75; 8])
        .unwrap();
    fs::write(&replacement, b"keep me").unwrap();
    let GroupFailure::Publication(other) = other.finish().unwrap_err() else {
        panic!("unexpected failure")
    };
    assert_eq!(fs::read(&replacement).unwrap(), b"keep me");
    fs::copy(other.directory().join("capture.wav"), &source).unwrap();
    assert_eq!(PassTable::read(&source).unwrap().frames(), 1);
    let rejected = dir.path().join("wrong");
    assert_eq!(
        failure.retry(&rejected).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert!(!rejected.exists());
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn missing_last_frame_bad_channel_or_xrun_keep_only_one_common_prefix() {
    let arm = selection();
    let config = config(8, Some(2));
    for cause in [
        None,
        Some(InputError::Sample),
        Some(InputError::Shape),
        Some(InputError::Xrun),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("set");
        let (recorder, mut input) = group::start(&path, config, &arm).unwrap();
        input
            .push_interleaved(config.start, &[0., 1., 2., 3., 4., 5., 6., 7.])
            .unwrap();
        match cause {
            Some(InputError::Sample) => {
                let mut last = [1.; 8];
                last[7] = f32::NAN;
                assert_eq!(
                    input.push_interleaved(config.start + 1, &last),
                    Err(InputError::Sample)
                );
            }
            Some(InputError::Shape) => {
                // Packed width is six. The driver must still supply eight inputs.
                assert_eq!(
                    input.push_interleaved(config.start + 1, &[1.; 6]),
                    Err(InputError::Shape)
                );
            }
            Some(InputError::Xrun) => input.xrun(1).unwrap(),
            None => recorder.request_stop(),
            _ => unreachable!(),
        }
        let GroupFailure::Capture(failure) = recorder.finish().unwrap_err() else {
            panic!("published damaged group")
        };
        assert_eq!(failure.progress.loss.map(|l| l.cause), cause);
        assert_eq!(failure.prefix_end, config.start + 1);
        assert!(!path.exists());
        let prefix = failure.partial.unwrap();
        assert_eq!(prefix.frames(), 1);
        let spool = prefix.path().parent().unwrap();
        assert!(spool.join("plan.json").is_file());
        assert_eq!(spool.read_dir().unwrap().count(), 2);
        let recovered = dir.path().join("prefix.wav");
        prefix.save_as(&recovered).unwrap();
        assert!(PassTable::read(&recovered).unwrap().get(0).unwrap().partial);
        check_pcm(&recovered, config, 6, &[4., 5., 0., 4., 6., 7.]);
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn abort_or_unstarted_stop_leaves_no_directory_or_file() {
    let arm = selection();
    let dir = tempfile::tempdir().unwrap();
    let config = config(8, None);
    let path = dir.path().join("set");
    let (a, mut input) = group::start(&path, config, &arm).unwrap();
    input.push_interleaved(config.start, &[1.; 8]).unwrap();
    a.abort().unwrap();
    assert_eq!(
        input.push_interleaved(config.start + 1, &[1.; 8]),
        Err(InputError::Stopped)
    );
    let (b, _empty) = group::start(&path, config, &arm).unwrap();
    let GroupFailure::Capture(failure) = b.finish().unwrap_err() else {
        panic!("expected no data")
    };
    assert!(failure.partial.is_none());
    let (c, _input) = group::start(&path, config, &arm).unwrap();
    drop(c);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn a_common_punch_keeps_the_first_and_last_delayed_sample_of_every_track() {
    use daw_lab_audio::capture::takes::Alignment;
    let arm = selection();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aligned");
    let config = config(8, Some(99));
    let first = config.start + 9;
    // 17 frames of capture latency. Raw interval [26,116), last block
    // starts at offset 115 and contributes one common frame.
    let timing = Alignment::ExistingMaterial {
        capture: 17,
        playback: 12,
    };
    let (recorder, mut input) = group::start_aligned(&path, config, &arm, first, timing).unwrap();
    let mut consumed = 0;
    for (n, used) in [(21, 0), (78, 73), (16, 16), (90, 1)] {
        let data: Vec<_> = (consumed..consumed + n)
            .flat_map(|frame| {
                (0..8).map(move |port| {
                    if (26..116).contains(&frame) {
                        sample(frame, port)
                    } else {
                        f32::NAN
                    }
                })
            })
            .collect();
        let at = config.start + consumed as i64;
        assert_eq!(
            realtime::measure(|| {
                assert_eq!(input.push_interleaved(at, &data), Ok(used));
            }),
            0
        );
        consumed += n;
        if consumed == 115 {
            assert_eq!(input.pending_tail(), Some(1));
        }
    }
    assert_eq!(input.remaining(), 0);
    let take = recorder.finish().unwrap();
    assert_eq!(take.manifest.start, first);
    assert_eq!(take.manifest.frames, 90);
    for (file, i) in take.manifest.files.iter().zip([1, 3, 4]) {
        let selected = &arm.tracks()[i];
        let expected: Vec<_> = (26..116)
            .flat_map(|frame| selected.inputs.iter().map(move |&port| sample(frame, port)))
            .collect();
        check_pcm(
            &path.join(&file.name),
            Config {
                start: first,
                ..config
            },
            selected.inputs.len() as u16,
            &expected,
        );
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn process_exit_keeps_the_routing_plan_and_recoverable_packed_prefix() {
    use daw_lab_audio::capture::takes::Recovery;
    use std::{
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    const CHILD: &str = "RADOUR_TAKES_GROUP_EXIT_TEST";
    let arm = selection();
    let config = config(8, Some(13));
    if let Some(root) = std::env::var_os(CHILD) {
        let root = Path::new(&root);
        assert_eq!(root, std::env::current_dir().unwrap());
        assert_eq!(fs::read(root.join("test-marker")).unwrap(), b"private");
        let (recorder, mut input) = group::start(root.join("missing"), config, &arm).unwrap();
        input
            .push_interleaved(config.start, &[0., 1., 2., 3., 4., 5., 6., 7.])
            .unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        while recorder.progress().written != 1 {
            assert!(Instant::now() < limit);
            thread::sleep(Duration::from_millis(1));
        }
        // Only this disposable subprocess exits without running Drop.
        std::process::exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("test-marker"), b"private").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_exit_keeps_the_routing_plan_and_recoverable_packed_prefix",
        ])
        .env(CHILD, &root)
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!root.join("missing").exists());
    let mut spools = root
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir());
    let spool = spools.next().unwrap();
    assert!(spools.next().is_none());
    let plan: serde_json::Value =
        serde_json::from_slice(&fs::read(spool.join("plan.json")).unwrap()).unwrap();
    assert_eq!(plan["tracks"], serde_json::to_value(arm.tracks()).unwrap());
    assert_eq!(plan["inputs"], config.channels);
    assert_eq!(plan["start"], config.start);
    let partial = spool
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "partial"))
        .unwrap();
    let receipt = Recovery::open_pending(&partial).unwrap();
    assert_eq!(receipt.frames(), 1);
    let saved = root.join("recovered.wav");
    receipt.save_as(&saved).unwrap();
    check_pcm(&saved, config, 6, &[4., 5., 0., 4., 6., 7.]);
    assert!(partial.exists());
    let limits = group::GroupLimits::default();
    let pending = group::list_group(&spool, limits).unwrap();
    assert_eq!(pending.state, group::GroupState::Pending);
    let restored = root.join("restored");
    let info = group::recover_group(&spool, &restored, limits).unwrap();
    assert!(info.recovered && info.partial);
    assert_eq!(info.requested_end, config.end);
    assert_eq!(info.end, config.start + 1);
    assert_eq!(group::list_group(&restored, limits).unwrap(), info);
    for (name, samples) in [
        ("track-0002.wav", &[4.][..]),
        ("track-0004.wav", &[5., 0.][..]),
        ("track-0005.wav", &[4., 6., 7.][..]),
    ] {
        check_pcm(&restored.join(name), config, samples.len() as u16, samples);
    }
    assert!(partial.exists());
}
