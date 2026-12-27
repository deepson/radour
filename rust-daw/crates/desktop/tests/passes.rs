// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(all(unix, target_has_atomic = "64"))]
use daw_lab_audio::{
    capture::takes::{Config, Punch, start_punched},
    wave::WaveLayout,
};
use serde_json::{Value, json};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const START: i64 = (1 << 32) + 71;
const INPUT: &str = "Голос «1».wav";
const OUT: &str = "Готовые дубли";
const SPLIT: &[&str] = &["--split-passes", INPUT, "--out", OUT];
const CAN_RENAME: bool = cfg!(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
));

fn sample(frame: usize, channel: usize) -> f32 {
    (frame * 6 + channel) as f32 / 256. - 0.25
}

// One commit, three windows of 5 + 5 + 3 frames. The first receipt covers
// the whole callback, so recovery should match the ordinary file exactly.
fn record(dir: &Path, interrupted: bool) -> PathBuf {
    let path = dir.join(if interrupted { "absent.wav" } else { INPUT });
    let config = Config {
        rate: 48000,
        channels: 6,
        start: START,
        end: None,
        max_block: 22,
        queue_frames: 22,
    };
    let punch = Punch {
        start: START + 3,
        end: Some(START + 8),
        repeat_every: Some(8),
    };
    let (recorder, mut input) = start_punched(&path, config, punch).unwrap();
    let data: Vec<_> = (0..22)
        .flat_map(|frame| (0..6).map(move |ch| sample(frame, ch)))
        .collect();
    assert_eq!(input.push_interleaved(START, &data), Ok(13));
    if interrupted {
        input.xrun(1).unwrap();
        let partial = recorder.finish().unwrap_err().partial.unwrap();
        assert!(!path.exists());
        partial.path().to_owned()
    } else {
        recorder.finish().unwrap().path
    }
}

fn invoke(dir: &Path, args: &[impl AsRef<OsStr>]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_daw-lab"))
        .current_dir(dir)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .args(args)
        .output()
        .unwrap()
}

fn run(dir: &Path, args: &[impl AsRef<OsStr>]) -> Value {
    let output = invoke(dir, args);
    assert!(output.status.success(), "{output:?}");
    let line = String::from_utf8(output.stdout).unwrap();
    assert_eq!(line.lines().count(), 1);
    serde_json::from_str(&line).unwrap()
}

fn refused(dir: &Path, args: &[&str]) -> String {
    let output = invoke(dir, args);
    assert!(!output.status.success(), "{args:?} {output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(!message.trim().is_empty());
    assert!(!message.contains("panicked"));
    message
}

fn verify(info: &Value) {
    assert_eq!(info["frames"], 13);
    assert_eq!(info["pass_count"], 3);
    assert_eq!(info["rate"], 48000);
    assert_eq!(info["channels"], 6);
    assert_eq!(info["time_reference"], START + 3);
    assert_eq!(info["split_bytes"], 3 * 668 + 13 * 6 * 4);
    assert_eq!(
        info["punch"],
        json!({"start": START + 3, "end": START + 8, "repeat_every": 8})
    );
    let passes = info["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 3);
    for (i, pass) in passes.iter().enumerate() {
        let start = START + 3;
        let n = if i == 2 { 3 } else { 5 };
        let input = start + i as i64 * 8;
        let source = i as i64 * 5;
        assert_eq!(
            pass,
            &json!({
                "index": i,
                "file": format!("pass-000{}.wav", i + 1),
                "partial": i == 2,
                "frames": n,
                "time_reference": start,
                "source": {"start": source, "end": source + n},
                "input": {"start": input, "end": input + n},
                "timeline": {"start": start, "end": start + n},
            })
        );
    }
}

#[test]
fn list_then_split_preserves_all_samples_and_the_folded_time_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let source = record(dir, false);
    let original = fs::read(&source).unwrap();
    let list = run(dir, &["--list-passes", INPUT]);
    assert_eq!(list["status"], "listed");
    assert_eq!(list["input"], INPUT);
    assert_eq!(list.get("output"), Some(&Value::Null));
    verify(&list);
    assert_eq!(dir.read_dir().unwrap().count(), 1);
    if !CAN_RENAME {
        refused(dir, SPLIT);
        assert!(!dir.join(OUT).exists());
        return;
    }
    let split = run(dir, SPLIT);
    verify(&split);
    assert_eq!(split["status"], "split");
    assert_eq!(split["input"], INPUT);
    assert_eq!(split["output"], OUT);
    assert_eq!(dir.join(OUT).read_dir().unwrap().count(), 3);
    assert!(refused(dir, SPLIT).contains("новое"));
    for (i, pass) in split["passes"].as_array().unwrap().iter().enumerate() {
        let file = dir.join(OUT).join(pass["file"].as_str().unwrap());
        let mut handle = File::open(&file).unwrap();
        let wave = WaveLayout::inspect(&mut handle).unwrap();
        assert_eq!(
            wave.time_reference(&mut handle).unwrap(),
            Some((START + 3) as u64)
        );
        assert_eq!(wave.channels(), 6);
        let mut reader = hound::WavReader::open(file).unwrap();
        let mut pcm = reader.samples::<f32>();
        for frame in 0..if i == 2 { 3 } else { 5 } {
            for channel in 0..6 {
                assert_eq!(
                    pcm.next().unwrap().unwrap(),
                    sample(3 + 8 * i + frame, channel)
                );
            }
        }
        assert!(pcm.next().is_none());
    }
    assert_eq!(fs::read(source).unwrap(), original);
}

#[test]
fn recover_reads_only_the_pending_prefix_and_preserves_both_files_on_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let source = record(dir, false);
    let pending = record(dir, true);
    let partial = pending.file_name().unwrap().to_str().unwrap();
    // Managed failures can leave a perfectly sealed prefix. Even before
    // appending the torn tail it must be salvaged explicitly.
    assert!(refused(dir, &["--list-passes", partial]).contains("--recover-passes"));
    refused(dir, &["--split-passes", partial, "--out", OUT]);
    assert!(
        refused(dir, &["--recover-passes", partial, "--out", "copy.partial"]).contains(".partial")
    );
    assert_eq!(dir.read_dir().unwrap().count(), 2);
    let mut torn = fs::read(&pending).unwrap();
    torn.extend_from_slice(&[0x01, 0x02, 0x03]);
    fs::write(&pending, &torn).unwrap();
    refused(dir, &["--list-passes", partial]);
    let args = ["--recover-passes", partial, "--out", "saved.wav"];
    let info = run(dir, &args);
    assert_eq!(info["status"], "recovered");
    assert_eq!(info["input"], partial);
    assert_eq!(info["output"], "saved.wav");
    verify(&info);
    refused(dir, &args);
    verify(&run(dir, &["--list-passes", "saved.wav"]));
    assert_eq!(
        fs::read(dir.join("saved.wav")).unwrap(),
        fs::read(source).unwrap()
    );
    assert_eq!(fs::read(pending).unwrap(), torn);
    assert_eq!(dir.read_dir().unwrap().count(), 3);
}

#[test]
fn malformed_requests_and_corruption_have_no_side_effects_or_success_json() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let file = record(dir, false);
    for args in [
        &["--list-passes"][..],
        &["--list-passes", INPUT, "--out", OUT],
        &["--split-passes", INPUT],
        &["--split-passes", INPUT, "--out"],
        &["--split-passes", INPUT, "--out", ""],
        &["--split-passes", INPUT, "--out", "--live"],
        &["--split-passes", INPUT, "--out", OUT, "--out", "other"],
        &["--recover-passes", INPUT, "--out", "other.wav"],
        &["--recover-passes", INPUT, "--out", "other.wav", "--live"],
    ] {
        refused(dir, args);
    }
    let mut corrupted = fs::read(&file).unwrap();
    *corrupted.last_mut().unwrap() ^= 1;
    fs::write(&file, &corrupted).unwrap();
    assert!(refused(dir, &["--list-passes", INPUT]).contains("rdtk"));
    refused(dir, SPLIT);
    assert_eq!(fs::read(&file).unwrap(), corrupted);
    assert_eq!(dir.read_dir().unwrap().count(), 1);
}

#[test]
fn native_non_utf8_names_are_reversible_in_json() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = OsString::from_vec(b"input-\xff.wav".to_vec());
    let out = OsString::from_vec(b"dir-\xfe".to_vec());
    fs::rename(record(dir, false), dir.join(&input)).unwrap();
    let list = run(dir, &[OsStr::new("--list-passes"), &input]);
    assert_eq!(list["input"], json!({"bytes": b"input-\xff.wav"}));
    if CAN_RENAME {
        let split = run(
            dir,
            &[
                OsStr::new("--split-passes"),
                &input,
                OsStr::new("--out"),
                &out,
            ],
        );
        assert_eq!(split["output"], json!({"bytes": b"dir-\xfe"}));
        assert!(dir.join(out).join("pass-0003.wav").is_file());
    }
}

// Return the private group spool after the writer and controller have
// exited. The CLI must work independently in a new process.
fn group_spool(dir: &Path, complete: bool) -> (String, PathBuf) {
    use daw_lab_audio::capture::takes::group::{self, ArmSet, GroupFailure, Track};
    let arm = ArmSet::new(
        4,
        vec![
            Track {
                id: "Voice".into(),
                inputs: vec![1],
                armed: true,
                record_safe: false,
            },
            Track {
                id: "Guide".into(),
                inputs: vec![2],
                armed: false,
                record_safe: true,
            },
            Track {
                id: "Room".into(),
                inputs: vec![3, 0],
                armed: true,
                record_safe: false,
            },
        ],
    )
    .unwrap();
    let config = Config {
        rate: 48000,
        channels: 4,
        start: START,
        end: Some(START + 7),
        max_block: 8,
        queue_frames: 8,
    };
    let path = dir.join("not-published");
    let (recorder, mut input) = group::start(&path, config, &arm).unwrap();
    let frames = if complete { 7 } else { 6 };
    let data: Vec<_> = (0..frames)
        .flat_map(|frame| (0..4).map(move |channel| sample(frame, channel)))
        .collect();
    input.push_interleaved(START, &data).unwrap();
    if complete {
        fs::write(&path, b"preserve").unwrap();
    } else {
        input.xrun(1).unwrap();
    }
    let file = match recorder.finish().unwrap_err() {
        GroupFailure::Capture(failure) if !complete => failure.partial.unwrap().path().to_owned(),
        GroupFailure::Publication(failure) if complete => failure.directory().join("capture.wav"),
        failure => panic!("unexpected failure {failure}"),
    };
    (
        file.parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned(),
        file,
    )
}

#[test]
fn list_and_recover_pending_and_complete_groups_in_separate_processes() {
    if !CAN_RENAME {
        return;
    }
    for complete in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (source, audio) = group_spool(dir, complete);
        let plan = dir.join(&source).join("plan.json");
        let before = fs::read(&plan).unwrap();
        let mut bytes = fs::read(&audio).unwrap();
        if !complete {
            bytes.extend_from_slice(b"tail");
            fs::write(&audio, &bytes).unwrap();
        }
        let info = run(dir, &["--list-group", &source]);
        assert_eq!(info["status"], "listed");
        assert_eq!(info["state"], if complete { "ready" } else { "pending" });
        assert_eq!(info["input"], source);
        assert!(info["output"].is_null());
        let frames: usize = if complete { 7 } else { 6 };
        assert_eq!(info["time_reference"], START);
        assert_eq!(info["requested_end"], START + 7);
        assert_eq!(info["end"], START + frames as i64);
        assert_eq!(info["inputs"], 4);
        assert_eq!(info["channels"], 3);
        assert_eq!(info["tracks"][1]["record_safe"], true);
        assert_eq!(info["files"], json!(["track-0001.wav", "track-0003.wav"]));
        assert_eq!(info["output_bytes"], 2 * 668 + 3 * frames * 4);
        assert_eq!(info["ignored_bytes"], if complete { 0 } else { 4 });
        let args = ["--recover-group", &source, "--out", OUT];
        let saved = run(dir, &args);
        assert_eq!(saved["status"], "recovered");
        assert_eq!(saved["output"], OUT);
        let reopened = run(dir, &["--list-group", OUT]);
        for report in [&saved, &reopened] {
            assert_eq!(report["state"], "published");
            assert_eq!(report["partial"], !complete);
            assert_eq!(report["recovered"], true);
            for key in [
                "files",
                "tracks",
                "frames",
                "time_reference",
                "end",
                "ignored_bytes",
                "requested_end",
            ] {
                assert_eq!(report[key], info[key]);
            }
        }
        assert!(refused(dir, &args).contains("новое"));
        assert_eq!(dir.join(OUT).read_dir().unwrap().count(), 3);
        for (name, channels) in [
            ("track-0001.wav", &[1][..]),
            ("track-0003.wav", &[3, 0][..]),
        ] {
            let path = dir.join(OUT).join(name);
            let mut reader = hound::WavReader::open(&path).unwrap();
            let mut pcm = reader.samples::<f32>();
            for frame in 0..frames {
                for &channel in channels {
                    assert_eq!(pcm.next().unwrap().unwrap(), sample(frame, channel));
                }
            }
            assert!(pcm.next().is_none());
        }
        assert_eq!(fs::read(audio).unwrap(), bytes);
        assert_eq!(fs::read(plan).unwrap(), before);
    }
}

#[test]
fn group_cli_rejects_malformed_requests_and_damaged_plans_without_writing() {
    if !CAN_RENAME {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (source, audio) = group_spool(dir, false);
    let bytes = fs::read(&audio).unwrap();
    for args in [
        &["--list-group"][..],
        &["--list-group", &source, "--out", OUT],
        &["--recover-group", &source],
        &["--recover-group", &source, "--out", OUT, "trailing"],
        &["--recover-group", &source, "--out", ""],
        &[
            "--recover-group",
            &source,
            "--out",
            &format!("{source}/inside"),
        ],
    ] {
        refused(dir, args);
    }
    let plan = dir.join(&source).join("plan.json");
    let mut changed: Value = serde_json::from_slice(&fs::read(&plan).unwrap()).unwrap();
    changed["tracks"][0]["id"] = json!("Another track");
    fs::write(&plan, serde_json::to_vec(&changed).unwrap()).unwrap();
    refused(dir, &["--list-group", &source]);
    assert!(refused(dir, &["--recover-group", &source, "--out", OUT]).contains("plan.json"));
    assert_eq!(fs::read(audio).unwrap(), bytes);
    assert_eq!(dir.read_dir().unwrap().count(), 1);
    assert_eq!(dir.join(source).read_dir().unwrap().count(), 2);
}
