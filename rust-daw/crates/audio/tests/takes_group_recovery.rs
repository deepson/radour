// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(
    unix,
    target_has_atomic = "64",
    any(target_os = "linux", target_os = "android", target_vendor = "apple")
))]
use daw_lab_audio::{
    capture::takes::{
        Config, PassLimits,
        group::{
            self, ArmSet, GroupFailure, GroupLimits, GroupState, Manifest, Track, list_group,
            recover_group,
        },
        recover_passes,
    },
    wave::WaveLayout,
};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

const START: i64 = (1 << 32) + 71;
const CFG: Config = Config {
    rate: 48000,
    channels: 5,
    max_block: 4096,
    queue_frames: 4096,
    start: START,
    end: Some(START + 2017),
};

fn arm() -> ArmSet {
    ArmSet::new(
        5,
        vec![
            Track {
                id: "pair".into(),
                inputs: vec![4, 1],
                armed: true,
                record_safe: false,
            },
            Track {
                id: "protected".into(),
                inputs: vec![2],
                armed: false,
                record_safe: true,
            },
            Track {
                id: "mono".into(),
                inputs: vec![0],
                armed: true,
                record_safe: false,
            },
        ],
    )
    .unwrap()
}

fn sample(frame: usize, port: usize) -> f32 {
    if port == 2 || port == 3 {
        f32::NAN
    } else {
        (frame * 5 + port) as f32 / 65536. - 0.125
    }
}

fn record(dir: &Path, complete: bool) -> (PathBuf, PathBuf) {
    let path = dir.join(if complete { "occupied" } else { "missing" });
    let selected = arm();
    let (recorder, mut input) = group::start(&path, CFG, &selected).unwrap();
    let frames = if complete { 2017 } else { 2016 };
    let pcm: Vec<_> = (0..frames)
        .flat_map(|frame| (0..5).map(move |port| sample(frame, port)))
        .collect();
    input.push_interleaved(START, &pcm).unwrap();
    if complete {
        fs::write(&path, b"preserve").unwrap();
    } else {
        input.xrun(1).unwrap();
    }
    let file = match recorder.finish().unwrap_err() {
        GroupFailure::Capture(failure) if !complete => failure.partial.unwrap().path().to_owned(),
        GroupFailure::Publication(failure) if complete => failure.directory().join("capture.wav"),
        other => panic!("unexpected failure {other}"),
    };
    (file.parent().unwrap().to_owned(), file)
}

fn verify_output(dest: &Path, frames: usize) {
    let m = Manifest::read(dest).unwrap();
    assert_eq!(m.arming().unwrap(), arm());
    assert_eq!(m.files.len(), 2);
    assert_eq!(m.frames as usize, frames);
    for (i, ports) in [(0, &[4, 1][..]), (1, &[0][..])] {
        let path = dest.join(&m.files[i].name);
        let mut file = File::open(path).unwrap();
        let layout = WaveLayout::inspect(&mut file).unwrap();
        assert_eq!(layout.channels() as usize, ports.len());
        assert_eq!(
            layout.time_reference(&mut file).unwrap(),
            Some(START as u64)
        );
        let mut samples = vec![0.; frames * ports.len()];
        let mut scratch = vec![0; samples.len() * 4];
        layout
            .read_interleaved(&mut file, 0, &mut samples, &mut scratch)
            .unwrap();
        for (frame, row) in samples.chunks_exact(ports.len()).enumerate() {
            for (&saved, &port) in row.iter().zip(ports) {
                assert_eq!(saved.to_bits(), sample(frame, port).to_bits());
            }
        }
    }
}

#[test]
fn recover_a_copied_spool_with_stale_lengths_or_a_complete_retained_take() {
    for complete in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (original, audio) = record(root, complete);
        let copied = root.join("Копия");
        fs::create_dir(&copied).unwrap();
        let plan = fs::read(original.join("plan.json")).unwrap();
        let mut bytes = fs::read(&audio).unwrap();
        if !complete {
            // The crash left a torn RIFF length and seven unconfirmed bytes.
            bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(b"unknown");
        }
        let source = copied.join(audio.file_name().unwrap());
        fs::write(&source, &bytes).unwrap();
        fs::write(copied.join("plan.json"), &plan).unwrap();
        let limits = GroupLimits::default();
        let listed = list_group(&copied, limits).unwrap();
        let frames = if complete { 2017 } else { 2016 };
        assert_eq!(
            listed.state,
            if complete {
                GroupState::Ready
            } else {
                GroupState::Pending
            }
        );
        assert!(!listed.recovered);
        assert_eq!(listed.partial, !complete);
        assert_eq!(listed.inputs, 5);
        assert_eq!(listed.channels, 3);
        assert_eq!(listed.requested_end, CFG.end);
        assert_eq!(listed.time_reference, START);
        assert_eq!(listed.end, START + frames);
        assert_eq!(listed.ignored_bytes, if complete { 0 } else { 7 });
        assert_eq!(listed.files, ["track-0001.wav", "track-0003.wav"]);
        assert_eq!(listed.output_bytes, 668 * 2 + frames as u64 * 3 * 4);
        let dest = root.join("fresh");
        let equal = GroupLimits {
            max_input_bytes: bytes.len() as u64,
            max_output_bytes: listed.output_bytes,
        };
        let too_small = GroupLimits {
            max_input_bytes: equal.max_input_bytes - 1,
            ..equal
        };
        assert_eq!(
            list_group(&copied, too_small).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        assert_eq!(
            recover_group(&copied, &dest, too_small).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        let too_small = GroupLimits {
            max_output_bytes: equal.max_output_bytes - 1,
            ..equal
        };
        assert_eq!(
            recover_group(&copied, &dest, too_small).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        assert!(!dest.exists());
        let published = recover_group(&copied, &dest, equal).unwrap();
        assert_eq!(published.state, GroupState::Published);
        assert_eq!(published.partial, !complete);
        assert!(published.recovered);
        assert_eq!(list_group(&dest, limits).unwrap(), published);
        assert_eq!(
            recover_group(&copied, &dest, limits).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert!(recover_group(&dest, root.join("copy2"), limits).is_err());
        assert_eq!(
            list_group(
                &dest,
                GroupLimits {
                    max_input_bytes: listed.output_bytes - 1,
                    ..limits
                }
            )
            .unwrap_err()
            .kind(),
            ErrorKind::FileTooLarge
        );
        verify_output(&dest, frames as usize);
        assert_eq!(fs::read(copied.join("plan.json")).unwrap(), plan);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(copied.read_dir().unwrap().count(), 2);
        if !complete {
            let extended = root.join("whole.wav");
            let info = recover_passes(&source, extended, PassLimits::default()).unwrap();
            assert_eq!(info.passes.frames(), frames as u64);
            assert!(info.passes.get(0).unwrap().partial);
        }
    }
}

#[test]
fn edited_plan_swapped_audio_unknown_files_and_symlinks_are_never_inferred() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (root, audio) = record(tmp.path(), false);
    let (foreign, alternate) = record(other.path(), false);
    let blob = fs::read(&audio).unwrap();
    let plan_path = root.join("plan.json");
    let plan = fs::read(&plan_path).unwrap();
    let limits = GroupLimits::default();
    let dest = tmp.path().join("out");
    let refused = || {
        assert!(list_group(&root, limits).is_err());
        assert!(recover_group(&root, &dest, limits).is_err());
        assert!(!dest.exists());
    };
    let mut json: serde_json::Value = serde_json::from_slice(&plan).unwrap();
    json["tracks"][0]["inputs"] = serde_json::json!([1, 4]);
    fs::write(&plan_path, serde_json::to_vec(&json).unwrap()).unwrap();
    refused();
    fs::write(&plan_path, vec![0; 256 * 1024 + 1]).unwrap();
    refused();
    fs::copy(foreign.join("plan.json"), &plan_path).unwrap();
    refused(); // same tracks, timing and PCM, distinct batch
    fs::write(&plan_path, &plan).unwrap();
    fs::copy(&alternate, &audio).unwrap();
    refused();
    let marker = blob.windows(4).position(|w| w == b"rdgp").unwrap();
    for index in [marker, marker + 4, marker + 8, marker + 39, blob.len() - 1] {
        let mut bad = blob.clone();
        bad[index] ^= 0x40;
        fs::write(&audio, bad).unwrap();
        refused();
    }
    fs::write(&audio, &blob).unwrap();
    let extra = root.join(".radour-other.partial");
    fs::copy(&audio, &extra).unwrap();
    refused();
    fs::remove_file(extra).unwrap();
    let moved = tmp.path().join("away");
    fs::rename(&audio, &moved).unwrap();
    symlink(&moved, &audio).unwrap();
    refused();
    fs::remove_file(&audio).unwrap();
    fs::rename(&moved, &audio).unwrap();
    fs::rename(&plan_path, &moved).unwrap();
    symlink(&moved, &plan_path).unwrap();
    refused();
    fs::remove_file(&plan_path).unwrap();
    fs::rename(&moved, &plan_path).unwrap();
    symlink(&root, &moved).unwrap();
    assert!(list_group(&moved, limits).is_err());
    assert!(recover_group(&moved, &dest, limits).is_err());
    assert!(recover_group(&root, moved.join("inside"), limits).is_err());
    assert!(recover_group(&root, root.join("inside"), limits).is_err());
    assert_eq!(root.read_dir().unwrap().count(), 2);
    assert!(list_group(&root, limits).is_ok());
}

#[test]
fn even_after_automatic_stop_wait_for_the_group_controller_to_release_the_plan() {
    let tmp = tempfile::tempdir().unwrap();
    let arm = arm();
    let (recorder, mut input) = group::start(tmp.path().join("final"), CFG, &arm).unwrap();
    input.push_interleaved(START, &vec![0.5; 2017 * 5]).unwrap();
    assert!(recorder.progress().stopping);
    let spool = tmp
        .path()
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let dest = tmp.path().join("early");
    let limits = GroupLimits::default();
    assert_eq!(
        list_group(&spool, limits).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(
        recover_group(&spool, &dest, limits).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert!(!dest.exists());
    let saved = recorder.finish().unwrap();
    let info = list_group(saved.path, limits).unwrap();
    assert_eq!(info.state, GroupState::Published);
    assert!(!info.partial && !info.recovered);
}
