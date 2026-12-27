// SPDX-License-Identifier: GPL-3.0-or-later
//! REC-08. Replay full input cycles saved by takes_dummy_session.py, then
//! compare with the WAVs referenced by the reopened native playlist.
#![cfg(all(unix, target_has_atomic = "64"))]
use daw_lab_audio::{
    capture::takes::{
        Alignment, Config, PassTable,
        group::{self, ArmSet, Track},
        start_aligned,
    },
    wave::{Encoding, WaveLayout},
};
use serde::Deserialize;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

const FIRST: i64 = 12013;
const LAST: i64 = 24516;
const FRAMES: usize = (LAST - FIRST) as usize;

#[derive(Deserialize)]
struct Replay {
    block: usize,
    begin: i64,
    stop: i64,
    files: [String; 4],
}

fn bytes(path: &Path, length: usize) -> Vec<u8> {
    let meta = path.symlink_metadata().unwrap();
    assert!(meta.is_file());
    assert_eq!(meta.len(), length as u64);
    fs::read(path).unwrap()
}

fn compare(dir: &Path, trial: usize, replay: &Replay, cue: i64) {
    let block = replay.block;
    assert!([64, 128, 256, 512, 1024].contains(&block));
    let capture = 73 + 3 * block / 4 + 16;
    let playback = 31 + block / 4 + 16 + 37;
    let transport = FIRST + capture as i64..LAST + capture as i64;
    let period = block as i64;
    assert_eq!(replay.begin, cue + (FIRST - 2048 - cue) / period * period);
    assert_eq!(
        replay.stop,
        cue + (transport.end - cue + period - 1) / period * period
    );
    let count = (replay.stop - replay.begin) as usize;

    let planes: [Vec<f32>; 2] = std::array::from_fn(|ch| {
        let path = dir.join(format!("raw-{trial}-{ch}.f32"));
        bytes(&path, count * 4)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&x| f32::from_le_bytes(x))
            .collect()
    });
    let config = Config {
        rate: 48000,
        channels: 2,
        start: replay.begin,
        end: Some(LAST),
        max_block: block,
        queue_frames: 16384,
    };
    let mode = Alignment::ExistingMaterial {
        capture: capture as u32,
        playback: playback as u32,
    };
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("rust.wav");
    let (recorder, mut input) = start_aligned(&path, config, FIRST, mode).unwrap();
    assert_eq!(input.input_range(), transport);
    // A group with the same route delay must produce the two mono WAVs
    // of the reopened native recording. A protected copy must stay absent.
    let mut arm = ArmSet::new(
        2,
        vec![
            Track {
                id: "L".into(),
                inputs: vec![0],
                armed: false,
                record_safe: false,
            },
            Track {
                id: "safe".into(),
                inputs: vec![0, 1],
                armed: false,
                record_safe: true,
            },
            Track {
                id: "R".into(),
                inputs: vec![1],
                armed: false,
                record_safe: false,
            },
        ],
    )
    .unwrap();
    let report = arm.arm_group(&["L", "safe", "R"], true).unwrap();
    assert_eq!(report.protected, ["safe"]);
    let (group_recorder, mut group_input) =
        group::start_aligned(out.path().join("group"), config, &arm, FIRST, mode).unwrap();
    let mut last_block = 0;
    for i in (0..count).step_by(block) {
        let at = replay.begin + i as i64;
        assert_eq!(at, input.next_frame());
        let left = &planes[0][i..i + block];
        let right = &planes[1][i..i + block];
        last_block = input.push_planar(at, &[left, right]).unwrap();
        assert_eq!(group_input.push_planar(at, &[left, right]), Ok(last_block));
        let pending = if input.next_frame() >= LAST && input.remaining() > 0 {
            Some(input.remaining() as u32)
        } else {
            None
        };
        assert_eq!(input.pending_tail(), pending);
        assert_eq!(group_input.pending_tail(), pending);
    }
    assert_eq!(input.remaining(), 0);
    assert_eq!(last_block as i64, transport.end - (replay.stop - period));
    let take = recorder.finish().unwrap();
    assert_eq!(take.progress.written as usize, FRAMES);
    let group_take = group_recorder.finish().unwrap();
    assert_eq!(group_take.manifest.files.len(), 2);
    assert_eq!(group_take.manifest.frames, FRAMES as u64);
    assert_eq!(group_take.manifest.start, FIRST);
    let pass = PassTable::read(&path).unwrap().get(0).unwrap();
    assert_eq!(pass.timeline, FIRST..LAST);
    assert!(!pass.partial);
    let mut saved = File::open(path).unwrap();
    let layout = WaveLayout::inspect(&mut saved).unwrap();
    assert_eq!(
        layout.time_reference(&mut saved).unwrap(),
        Some(FIRST as u64)
    );
    let mut rust = vec![0.; FRAMES * 2];
    let mut scratch = vec![0; rust.len() * 4];
    layout
        .read_interleaved(&mut saved, 0, &mut rust, &mut scratch)
        .unwrap();

    for ch in 0..2 {
        let name = &replay.files[(trial - 1) * 2 + ch];
        assert_eq!(Path::new(name).file_name().unwrap(), name.as_str());
        let audio = dir.join("Base/interchange/Base/audiofiles").join(name);
        assert!(audio.symlink_metadata().unwrap().is_file());
        let mut file = File::open(audio).unwrap();
        let native = WaveLayout::inspect(&mut file).unwrap();
        assert_eq!(
            (native.rate(), native.channels(), native.frames()),
            (48000, 1, FRAMES as u64)
        );
        assert_eq!(native.encoding(), Encoding::F32);
        if let Some(position) = native.time_reference(&mut file).unwrap() {
            assert_eq!(position, FIRST as u64);
        }
        let mut samples = vec![0.; FRAMES];
        native
            .read_channel(&mut file, 0, 0, &mut samples, &mut scratch)
            .unwrap();
        let track = &group_take.manifest.files[ch];
        assert_eq!(track.id, ["L", "R"][ch]);
        let mut group_file = File::open(group_take.path.join(&track.name)).unwrap();
        let grouped = WaveLayout::inspect(&mut group_file).unwrap();
        let mut mono = vec![0.; FRAMES];
        grouped
            .read_channel(&mut group_file, 0, 0, &mut mono, &mut scratch)
            .unwrap();
        let expected = bytes(&dir.join(format!("input-{trial}-{ch}.f32")), FRAMES * 4);
        for (frame, (raw, from_file)) in expected.as_chunks::<4>().0.iter().zip(samples).enumerate()
        {
            let from_input = u32::from_le_bytes(*raw);
            assert_eq!(
                from_input,
                mono[frame].to_bits(),
                "group take {trial} ch {ch} frame {frame}"
            );
            assert_eq!(
                from_input,
                from_file.to_bits(),
                "native take {trial} ch {ch} frame {frame}"
            );
            assert_eq!(
                from_input,
                rust[frame * 2 + ch].to_bits(),
                "Rust take {trial} ch {ch} frame {frame}"
            );
        }
    }
    println!("PASS {block} take {trial}, {FRAMES} stereo frames, final block {last_block}");
}

#[test]
#[ignore = "requires full native Dummy cases from takes_dummy_session.py"]
fn compare_reopened_dummy_sessions() {
    let work = PathBuf::from(
        std::env::var_os("RADOUR_TAKES_SESSION").expect("supply the private probe directory"),
    );
    let mut count = 0;
    for name in [
        "safe-64",
        "safe-128",
        "safe-256",
        "safe-512",
        "safe-1024",
        "aligned-256",
        "plus-one-256",
    ] {
        let dir = work.join(name);
        if !dir.try_exists().unwrap() {
            continue;
        }
        assert!(dir.join(".record-guard-synthetic").is_file());
        let replay: Replay =
            serde_json::from_slice(&fs::read(dir.join("replay.json")).unwrap()).unwrap();
        let cue = match name {
            "aligned-256" => 3805,
            "plus-one-256" => 3804,
            _ => 3821,
        };
        println!("CASE {name}");
        for trial in 1..=2 {
            compare(&dir, trial, &replay, cue);
        }
        count += 1;
    }
    assert!(count > 0, "missing native captures");
    println!("{count} sessions, {} samples compared", count * FRAMES * 4);
}
