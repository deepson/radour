// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(unix, target_has_atomic = "64"))]
use daw_lab_audio::{
    capture::takes::{
        Config, PassLimits, PassTable, Punch, list_passes, recover_passes, split_passes,
        start_punched,
    },
    wave::{Encoding, WaveLayout},
};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

const START: i64 = (1 << 32) + 71;
const CAN_RENAME: bool = cfg!(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
));

fn sample(index: usize) -> f32 {
    match index % 251 {
        0 => -0.,
        1 => f32::from_bits(1),
        2 => -32.,
        3 => 32.,
        _ => ((index as i32 % 65521) - 32000) as f32 / 2048.,
    }
}

// One callback encompassing pre-roll, several windows, gaps and a short tail.
fn record(path: &Path, channels: u16, width: i64, gap: i64, frames: usize) -> Vec<f32> {
    let config = Config {
        rate: 96000,
        channels,
        start: START,
        end: None,
        max_block: frames,
        queue_frames: frames,
    };
    let punch = Punch {
        start: START + 13,
        end: Some(START + 13 + width),
        repeat_every: Some(width + gap),
    };
    let (recorder, mut input) = start_punched(path, config, punch).unwrap();
    let mut pcm = Vec::new();
    let mut expected = Vec::new();
    for frame in 0..frames {
        let rel = frame as i64 - 13;
        for _ in 0..channels {
            let value = sample(pcm.len());
            if rel >= 0 && rel % (width + gap) < width {
                pcm.push(value);
                expected.push(value);
            } else {
                pcm.push(f32::NAN);
            }
        }
    }
    let accepted = input.push_interleaved(START, &pcm).unwrap();
    assert_eq!(accepted * usize::from(channels), expected.len());
    recorder.finish().unwrap();
    expected
}

fn assert_no_output(file: &Path, out: &Path, limits: PassLimits) {
    let before = out.parent().unwrap().read_dir().unwrap().count();
    let error = split_passes(file, out, limits).unwrap_err();
    if !CAN_RENAME {
        assert_eq!(error.kind(), ErrorKind::Unsupported);
    }
    assert!(out.symlink_metadata().is_err());
    assert_eq!(out.parent().unwrap().read_dir().unwrap().count(), before);
}

#[test]
fn inspect_and_extract_each_channel_with_folded_timing_and_an_exact_tail() {
    for channels in [1, 2, 6, 64] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("input.wav");
        let out = dir.path().join("passes");
        let expected = record(&file, channels, 6001, 307, 13 + 4 * 6308 + 101);
        let original = fs::read(&file).unwrap();
        let info = list_passes(&file, PassLimits::default()).unwrap();
        assert_eq!((info.rate, info.channels), (96000, channels));
        assert_eq!(info.passes, PassTable::read(&file).unwrap());
        assert_eq!(info.passes.len(), 5);
        assert_eq!(info.passes.frames(), 24105);
        assert_eq!(
            info.split_bytes().unwrap(),
            expected.len() as u64 * 4 + 5 * 668
        );
        for (i, pass) in info.passes.iter().enumerate() {
            let input_at = START + 13 + i as i64 * 6308;
            let source_at = i as u64 * 6001;
            let length = if i == 4 { 101 } else { 6001 };
            assert_eq!(pass.index, i as u64);
            assert_eq!(pass.input, input_at..input_at + length);
            assert_eq!(pass.source, source_at..source_at + length as u64);
            assert_eq!(pass.timeline, START + 13..START + 13 + length);
            assert_eq!(pass.partial, i == 4);
            assert_eq!(pass.file_name(), format!("pass-000{}.wav", i + 1));
        }
        assert_eq!(fs::read(&file).unwrap(), original);
        if !CAN_RENAME {
            assert_no_output(&file, &out, PassLimits::default());
            continue;
        }
        let written = split_passes(&file, &out, PassLimits::default()).unwrap();
        assert_eq!(written, info);
        assert_eq!(out.read_dir().unwrap().count(), 5);
        let mut bytes = 0;
        let mut actual = Vec::new();
        for pass in written.passes.iter() {
            let path = out.join(pass.file_name());
            let mut handle = File::open(&path).unwrap();
            let layout = WaveLayout::inspect(&mut handle).unwrap();
            assert_eq!(
                layout.time_reference(&mut handle).unwrap(),
                Some((START + 13) as u64)
            );
            assert_eq!(layout.encoding(), Encoding::F32);
            assert_eq!(layout.rate(), 96000);
            assert_eq!(layout.channels(), channels);
            assert_eq!(layout.frames(), if pass.partial { 101 } else { 6001 });
            bytes += handle.metadata().unwrap().len();
            assert!(PassTable::read(&path).is_err()); // standalone, no embedded loop
            assert!(list_passes(&path, PassLimits::default()).is_err());
            let reader = hound::WavReader::open(&path).unwrap();
            actual.extend(reader.into_samples::<f32>().map(|x| x.unwrap().to_bits()));
        }
        assert_eq!(bytes, info.split_bytes().unwrap());
        assert_eq!(actual.len(), expected.len());
        assert!(
            actual
                .into_iter()
                .eq(expected.into_iter().map(f32::to_bits))
        );
        assert_eq!(fs::read(&file).unwrap(), original);
    }
}

#[test]
fn limits_include_partial_pass_headers_and_accept_equality() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input.wav");
    let out = dir.path().join("passes");
    record(&file, 2, 10, 0, 40);
    let exact = PassLimits {
        max_input_bytes: fs::metadata(&file).unwrap().len(),
        max_output_bytes: 668 * 3 + 27 * 8,
        max_passes: 3,
    };
    let info = list_passes(&file, exact).unwrap();
    for limits in [
        PassLimits {
            max_input_bytes: exact.max_input_bytes - 1,
            ..exact
        },
        PassLimits {
            max_passes: 2,
            ..exact
        },
    ] {
        assert_eq!(
            list_passes(&file, limits).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        assert_no_output(&file, &out, limits);
    }
    let small = PassLimits {
        max_output_bytes: exact.max_output_bytes - 1,
        ..exact
    };
    assert_eq!(list_passes(&file, small).unwrap(), info);
    assert_no_output(&file, &out, small);
    if CAN_RENAME {
        assert_eq!(split_passes(&file, &out, exact).unwrap(), info);
    }
}

#[test]
fn many_passes_work_with_a_small_file_descriptor_budget() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("quick.wav");
    let out = dir.path().join("clips");
    record(&file, 1, 1, 0, 13 + 257);
    if !CAN_RENAME {
        return assert_no_output(&file, &out, PassLimits::default());
    }
    let info = split_passes(&file, &out, PassLimits::default()).unwrap();
    assert_eq!(info.passes.len(), 257);
    assert_eq!(out.read_dir().unwrap().count(), 257);
    assert!(out.join("pass-0257.wav").is_file());
    let other = dir.path().join("too-many.wav");
    record(&other, 1, 1, 0, 13 + 1025);
    assert_eq!(
        list_passes(&other, PassLimits::default())
            .unwrap_err()
            .kind(),
        ErrorKind::FileTooLarge
    );
    assert_no_output(&other, &dir.path().join("refused"), PassLimits::default());
}

// Independent construction of the two digest fields, to distinguish a
// correctly checksummed but invalid sample from an ordinary checksum error.
fn refresh_hash(bytes: &mut [u8], marker: usize) {
    let metadata = &bytes[marker..marker + 48];
    let count = &bytes[marker + 48..marker + 56];
    let pcm = blake3::hash(&bytes[marker + 128 + 8..]);
    let mut proof = blake3::Hasher::new();
    proof.update(metadata).update(count).update(pcm.as_bytes());
    for at in [marker + 56, marker + 96] {
        bytes[at..at + 32].copy_from_slice(proof.finalize().as_bytes());
    }
}

#[test]
fn damaged_or_unsealed_table_and_invalid_audio_never_create_any_directory() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input.wav");
    let out = dir.path().join("passes");
    record(&file, 6, 12, 3, 90);
    let original = fs::read(&file).unwrap();
    let marker = original.windows(4).position(|k| k == b"rdtk").unwrap();
    let rejected = |bytes: &[u8]| {
        fs::write(&file, bytes).unwrap();
        assert!(list_passes(&file, PassLimits::default()).is_err());
        assert_no_output(&file, &out, PassLimits::default());
        assert_eq!(fs::read(&file).unwrap(), bytes);
    };
    for index in [
        0,
        marker,
        marker + 8,
        marker + 16,
        marker + 24,
        marker + 40,
        marker + 48,
        marker + 56,
        marker + 96,
        original.len() - 1,
    ] {
        let mut bad = original.clone();
        bad[index] ^= 0x80;
        rejected(&bad);
    }
    rejected(&original[..original.len() - 1]);
    rejected(&original[..marker + 96]);
    rejected(b"ordinary input");
    let mut extended = original.clone();
    extended.push(0);
    rejected(&extended);
    let mut edited = original.clone();
    let last = edited.len() - 4;
    edited[last..].copy_from_slice(&0.5f32.to_le_bytes());
    refresh_hash(&mut edited, marker);
    fs::write(&file, &edited).unwrap();
    assert!(list_passes(&file, PassLimits::default()).is_ok());
    for value in [f32::NAN, f32::INFINITY, -32.1] {
        edited[last..].copy_from_slice(&value.to_le_bytes());
        refresh_hash(&mut edited, marker);
        rejected(&edited);
    }
}

#[test]
fn symlink_lock_directory_or_existing_output_never_replace_anything() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("source.wav");
    record(&file, 1, 20, 1, 17);
    let original = fs::read(&file).unwrap();
    let link = dir.path().join("link.wav");
    symlink(&file, &link).unwrap();
    let out = dir.path().join("new");
    for invalid in [&link, &dir.path().to_owned()] {
        assert!(list_passes(invalid, PassLimits::default()).is_err());
        assert_no_output(invalid, &out, PassLimits::default());
    }
    let lock = File::open(&file).unwrap();
    lock.try_lock().unwrap();
    assert_no_output(&file, &out, PassLimits::default());
    drop(lock);
    let hidden = dir.path().join("dangling");
    symlink(&out, &hidden).unwrap();
    let folder = dir.path().join("busy");
    fs::create_dir(&folder).unwrap();
    let sentinel = folder.join("private");
    fs::write(&sentinel, b"preserve").unwrap();
    for target in [&file, &link, &hidden, &folder, &sentinel] {
        assert!(split_passes(&file, target, PassLimits::default()).is_err());
    }
    assert_eq!(fs::read_link(&hidden).unwrap(), out);
    assert_eq!(fs::read_link(&link).unwrap(), file);
    assert_eq!(fs::read(&file).unwrap(), original);
    assert_eq!(fs::read(&sentinel).unwrap(), b"preserve");
    assert_eq!(folder.read_dir().unwrap().count(), 1);
    assert_eq!(dir.path().read_dir().unwrap().count(), 4);
}

fn interrupted(root: &Path) -> PathBuf {
    let config = Config {
        rate: 8000,
        channels: 2,
        start: START,
        end: None,
        max_block: 11,
        queue_frames: 11,
    };
    let window = Punch {
        start: START,
        end: Some(START + 4),
        repeat_every: Some(4),
    };
    let (recorder, mut input) = start_punched(root.join("absent.wav"), config, window).unwrap();
    input.push_interleaved(START, &[0.25; 22]).unwrap();
    let pending = root.read_dir().unwrap().next().unwrap().unwrap().path();
    assert!(recover_passes(&pending, root.join("active.wav"), PassLimits::default()).is_err());
    input.xrun(1).unwrap();
    let failed = recorder.finish().unwrap_err().partial.unwrap();
    assert_eq!(pending, failed.path());
    pending
}

#[test]
fn restore_verified_prefix_to_separate_bwf_under_all_limits_then_split() {
    let dir = tempfile::tempdir().unwrap();
    let pending = interrupted(dir.path());
    let saved = dir.path().join("saved.wav");
    let mut original = fs::read(&pending).unwrap();
    let size = original.len() as u64;
    original.extend_from_slice(b"torn");
    fs::write(&pending, &original).unwrap();
    let exact = PassLimits {
        max_input_bytes: size + 4,
        max_output_bytes: size,
        max_passes: 3,
    };
    assert!(list_passes(&pending, exact).is_err());
    for limits in [
        PassLimits {
            max_input_bytes: size,
            ..exact
        },
        PassLimits {
            max_output_bytes: size - 1,
            ..exact
        },
        PassLimits {
            max_passes: 2,
            ..exact
        },
    ] {
        assert_eq!(
            recover_passes(&pending, &saved, limits).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
    let info = recover_passes(&pending, &saved, exact).unwrap();
    assert_eq!(info.passes.frames(), 11);
    assert_eq!(info.passes.get(2).unwrap().source, 8..11);
    assert!(info.passes.get(2).unwrap().partial);
    assert_eq!(list_passes(&saved, exact).unwrap(), info);
    assert_eq!(fs::metadata(&saved).unwrap().len(), size);
    let restored = fs::read(&saved).unwrap();
    assert!(recover_passes(&pending, &saved, exact).is_err());
    assert!(recover_passes(&saved, dir.path().join("wrong.wav"), exact).is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    assert_eq!(fs::read(&pending).unwrap(), original);
    assert_eq!(fs::read(&saved).unwrap(), restored);
    if CAN_RENAME {
        let out = dir.path().join("split");
        assert_eq!(
            split_passes(&saved, &out, PassLimits::default()).unwrap(),
            info
        );
        let last = hound::WavReader::open(out.join("pass-0003.wav")).unwrap();
        assert_eq!(last.duration(), 3);
        assert!(last.into_samples::<f32>().all(|x| x.unwrap() == 0.25));
    }
}

#[test]
fn even_a_sealed_partial_requires_explicit_recovery_to_a_final_name() {
    let dir = tempfile::tempdir().unwrap();
    let pending = interrupted(dir.path());
    let original = fs::read(&pending).unwrap();
    // A verified, sealed prefix is precisely the dangerous case. Testing
    // only a torn WAV here would miss implicit acceptance of failed takes.
    let prefix = PassTable::read(&pending).unwrap();
    assert_eq!(prefix.frames(), 11);
    let limits = PassLimits::default();
    assert_eq!(
        list_passes(&pending, limits).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_no_output(&pending, &dir.path().join("split"), limits);
    for name in [".partial", "backup.partial", "Запись.wav.partial"] {
        let target = dir.path().join(name);
        assert_eq!(
            recover_passes(&pending, &target, limits)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        assert!(!target.exists());
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    let saved = dir.path().join("saved.wav");
    let info = recover_passes(&pending, &saved, limits).unwrap();
    assert_eq!(info.passes, prefix);
    assert_eq!(list_passes(&saved, limits).unwrap(), info);
    assert_eq!(fs::read(&pending).unwrap(), original);
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
}
