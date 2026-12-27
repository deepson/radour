// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Audio, Channels, Dialog, Pick, Preview, Width};
use crate::ardour::live::import_audio::MidiOptions;
use daw_lab_audio::wave::resample::Quality;
use serde_json::json;
use std::{collections::HashSet, fs, path::PathBuf, process::Command, sync::Arc};

fn dialog() -> Dialog {
    Dialog {
        token: Arc::new(()),
        choices: vec![
            "a.WEBM".into(),
            "b.mka".into(),
            "c.wav".into(),
            "d.mid".into(),
        ],
        checked: HashSet::new(),
        cursor: 0,
        lane: Some(("lane".into(), "Voice".into())),
        target: 1,
        lane_midi: false,
        options: MidiOptions::default(),
        quality: Some(Quality::High),
        summary: String::new(),
        inspected: None,
        midi_views: Vec::new(),
        inspecting: None,
        picking: None,
        audio: Audio::None,
        channels: Channels::Native,
        width: Width::None,
        checking_width: None,
        probing: None,
        start: 0,
        end: 480000,
        rate: 48000,
        head: 120000,
        context: false,
        origin: false,
        stamped: true,
        relative: false,
        from_drop: false,
        note: String::new(),
    }
}

fn request(d: &mut Dialog) -> Arc<PathBuf> {
    d.select_audio();
    let Audio::Loading(request) = &d.audio else {
        panic!("probe not requested");
    };
    d.probing = Some(gpui::Task::ready(()));
    request.clone()
}

#[test]
fn webm_cannot_fall_back_to_the_first_track_after_a_stale_or_failed_probe() {
    let mut d = dialog();
    let one = [d.choices[0].clone()];
    assert!(d.audio.confirmed(&one).is_err());
    d.mark(0);
    let stale = request(&mut d);
    assert_eq!(d.status()["stream"]["state"], "loading");
    assert_eq!(d.status()["quality"], "native");
    assert_eq!(d.status()["bwf"], false);
    assert_eq!(d.status()["at"], 120000);
    assert!(d.audio.confirmed(&one).is_err());
    d.mark(1);
    d.select_audio();
    assert_eq!(d.status()["stream"]["state"], "multiple");
    assert!(!d.audio.can_submit());
    assert!(d.audio.confirmed(&d.choices[..2]).is_err());
    d.mark(1);
    let current = request(&mut d);
    assert!(!Arc::ptr_eq(&stale, &current));
    d.finish_probe(&stale, Err("stale".into()));
    assert_eq!(d.status()["stream"]["state"], "loading");
    d.finish_probe(&current, Err("fd: unavailable".into()));
    d.audio.step(false);
    d.select_audio();
    assert_eq!(d.status()["stream"]["state"], "error");
    assert_eq!(d.status()["stream"]["error"], "fd: unavailable");
    assert!(!d.audio.can_submit());
    assert!(d.audio.confirmed(&one).is_err());
    d.replace(one.into(), true);
    let retry = request(&mut d);
    assert!(!Arc::ptr_eq(&current, &retry));
    d.replace(vec!["field.wav".into()], true);
    d.finish_probe(&retry, Err("stale".into()));
    d.select_audio();
    assert!(d.status()["stream"].is_null());
    assert_eq!(d.status()["quality"], "high");
    assert_eq!(d.status()["bwf"], true);
    assert!(d.audio.confirmed(&d.choices).unwrap().is_none());
    d.replace(vec!["notes.mid".into()], true);
    d.select_audio();
    assert!(d.midi());
    assert!(!d.stamped());
    assert!(d.status()["stream"].is_null());
}

fn lists_fd_input(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .take_while(|line| *line != "Output:")
        .skip_while(|line| *line != "Input:")
        .any(|line| line == "fd")
}

fn fd_input(program: &str) -> bool {
    Command::new(program)
        .env_clear()
        .args(["-hide_banner", "-protocols"])
        .output()
        .is_ok_and(|list| {
            list.status.success() && (lists_fd_input(&list.stdout) || lists_fd_input(&list.stderr))
        })
}

#[test]
fn explicit_delayed_track_is_staged_at_the_cursor_and_bound_to_the_probed_source() {
    if !fd_input("/usr/bin/ffmpeg") || !fd_input("/usr/bin/ffprobe") {
        eprintln!("Skipping the external soundtrack fixture without FFmpeg and ffprobe fd input");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("00-streams.mkv");
    assert!(
        Command::new("/usr/bin/ffmpeg")
            .env_clear()
            .args([
                "-nostdin",
                "-v",
                "error",
                "-n",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=64x64:r=10:d=1.5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=441:sample_rate=48000:duration=1",
                "-itsoffset",
                "0.25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=672:sample_rate=48000:duration=1",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-c:v",
                "mpeg4",
                "-threads:v",
                "1",
                "-c:a",
                "flac",
                "-metadata:s:a:0",
                "language=rus",
                "-metadata:s:a:0",
                "title=Голос",
                "-metadata:s:a:1",
                "language=eng",
                "-metadata:s:a:1",
                "title=Voice",
                "-disposition:a:0",
                "default",
                "-disposition:a:1",
                "0"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let mut d = dialog();
    d.replace(vec![path.clone()], true);
    let job = request(&mut d);
    d.finish_probe(&job, Ok(Pick::probe(&job).unwrap()));
    assert_eq!(d.status()["stream"]["index"], 1);
    assert_eq!(d.status()["stream"]["title"], "Голос");
    d.channel_key("2");
    assert!(d.status()["channel_error"].is_string());
    d.channel_key("1");
    assert!(d.status()["channel_error"].is_null());
    d.step_audio(false);
    assert_eq!(d.status()["channel_mode"], "native");
    assert!(!d.note.is_empty());
    assert_eq!(
        d.status()["stream"],
        json!({
            "state":"ready","index":2,"count":2,"codec":"flac","supported":true,
            "rate":48000,"channels":1,"start_frames":12000,"language":"eng","title":"Voice","error":null
        })
    );
    assert_eq!(d.status()["at"], 120000);
    assert_eq!(d.status()["track"], "lane");
    assert!(!d.stamped());
    assert!(d.audio.can_submit());
    assert!(d.audio.confirmed(&["else.mkv".into()]).is_err());
    let chosen = d.audio.confirmed(&d.choices).unwrap().unwrap();
    d.audio.step(true);
    assert_eq!(d.status()["stream"]["index"], 1);
    d.audio.step(true);
    assert_eq!(d.status()["stream"]["index"], 2);
    d.audio.step(false);
    assert_eq!(d.status()["stream"]["index"], 1);
    let target = tempfile::tempdir().unwrap();
    let name = chosen.stage(&path, target.path()).unwrap();
    assert_eq!(name, "00-streams-a2.wav");
    let mut file = hound::WavReader::open(target.path().join(name)).unwrap();
    assert_eq!(file.spec().sample_rate, 48000);
    assert_eq!(file.spec().channels, 1);
    assert_eq!(file.duration(), 48000);
    let samples = file
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(samples[1].abs() > 0.005);
    assert_eq!(
        samples
            .windows(2)
            .filter(|s| s[0] <= 0.0 && s[1] > 0.0)
            .count(),
        672
    );

    // Replacing with an identical copy changes the inode, leaving all
    // stream properties, file size and even source bytes unchanged.
    let other = dir.path().join("replacement.mkv");
    fs::copy(&path, &other).unwrap();
    fs::rename(&other, &path).unwrap();
    let empty = tempfile::tempdir().unwrap();
    assert!(chosen.stage(&path, empty.path()).is_err());
    let now = Pick::probe(&path).unwrap();
    fs::write(&path, [0; 16]).unwrap();
    assert!(now.stage(&path, empty.path()).is_err());
    assert_eq!(fs::read_dir(empty.path()).unwrap().count(), 0);
}

#[test]
fn channel_keys_keep_destinations_explicit_and_never_reuse_a_stale_choice() {
    let mut d = dialog();
    d.replace(vec!["00-poly.wav".into()], true);
    d.channel_key("с");
    assert_eq!(d.status()["channel_mode"], "split");
    assert_eq!(d.status()["track"], "new");
    assert!(!d.lane_available());
    d.channel_key("c");
    assert_eq!(d.status()["channel_mode"], "native");
    d.channel_key("2");
    assert_eq!(d.status()["channel_mode"], "mono");
    assert_eq!(d.status()["channel"], 2);
    assert!(d.lane_available());
    d.target = 1;
    assert_eq!(d.status()["track"], "lane");
    for _ in 0..65 {
        d.channel_key("+");
    }
    assert_eq!(d.status()["channel"], 64);
    d.channel_key("-");
    assert_eq!(d.status()["channel"], 63);
    d.channel_key("0");
    assert_eq!(d.status()["channel_mode"], "native");
    assert!(d.status()["channel"].is_null());
    d.channel_key("1");
    d.mark(0);
    d.mark(0);
    assert_eq!(d.status()["channel_mode"], "native");
    assert!(!d.note.is_empty());
    d.replace(vec!["field.flac".into()], true);
    d.channel_key("c");
    assert!(d.status()["channel_error"].is_null());
    d.replace(vec!["speech.mp3".into()], true);
    assert_eq!(d.status()["channel_mode"], "native");
    d.channel_key("c");
    assert!(d.status()["channel_error"].is_string());
    d.channel_key("0");
    assert!(d.status()["channel_error"].is_null());
    d.replace(vec!["part.mid".into()], true);
    d.channel_key("c");
    assert_eq!(d.status()["channel_mode"], "native");
    assert!(!d.channel_controls());
}

fn plan(d: &mut Dialog) -> Arc<Vec<PathBuf>> {
    d.plan_width();
    let Width::Loading(paths) = &d.width else {
        panic!("no channel preview")
    };
    d.checking_width = Some(gpui::Task::ready(()));
    paths.clone()
}

fn wave(path: &std::path::Path, channels: u16) {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..channels * 32 {
        writer.write_sample(i as i16).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn channel_preview_tracks_selection_identity_and_keeps_rejected_choices_editable() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.wav");
    let b = tmp.path().join("b.wav");
    wave(&a, 3);
    wave(&b, 1);
    let mut d = dialog();
    let token = d.token.clone();
    d.replace(vec![a.clone(), b.clone()], false);
    d.mark(0);
    let first = plan(&mut d);
    assert!(
        d.channels_ready(),
        "ordinary imports never wait for the probe"
    );
    d.channel_key("c");
    assert!(!d.channels_ready());
    d.mark(1);
    let both = plan(&mut d);
    let pair = Preview::inspect(&both, 48000, 0, 480000).unwrap();
    assert_eq!((pair.min, pair.max, pair.total), (1, 3, 4));
    assert!(pair.check(&[b.clone(), a.clone()]).is_err());
    d.finish_width(&token, &first, Err("stale".into()));
    assert_eq!(d.status()["channel_probe"]["state"], "loading");
    d.channel_key("2");
    d.finish_width(&token, &both, Ok(pair));
    assert_eq!(d.status()["channel"], 2);
    assert!(!d.channels_ready());
    assert!(d.channel_error().is_some());
    d.channel_key("1");
    assert!(d.channels_ready());

    d.replace(vec![a.clone()], true);
    let old = plan(&mut d);
    d.replace(vec![a.clone()], true);
    let current = plan(&mut d);
    assert!(!Arc::ptr_eq(&current, &old));
    assert!(!d.finish_width(&dialog().token, &current, Err("closed".into())));
    assert!(d.checking_width.is_some());
    d.finish_width(
        &token,
        &old,
        Ok(Preview::inspect(&old, 48000, 0, 480000).unwrap()),
    );
    assert_eq!(d.status()["channel_probe"]["state"], "loading");
    d.finish_width(
        &token,
        &current,
        Ok(Preview::inspect(&current, 48000, 0, 480000).unwrap()),
    );
    assert_eq!(
        d.status()["channel_probe"],
        json!({"state":"ready","min":3,"max":3,"total":3})
    );
    assert!(
        !d.channels_ready(),
        "three channels require a choice on the timeline"
    );
    d.target = 2;
    assert!(d.channels_ready());
    d.target = 0;
    d.channel_key("4");
    assert!(!d.channels_ready());
    d.channel_key("c");
    assert!(d.channels_ready());
    let Width::Ready(preview) = &d.width else {
        panic!("expected preview")
    };
    preview.check(&current).unwrap();
    let copy = tmp.path().join("copy");
    fs::copy(&a, &copy).unwrap();
    fs::rename(copy, &a).unwrap();
    assert!(preview.check(&current).is_err());
}

#[test]
fn a_failed_preview_preserves_native_import_and_blocks_only_explicit_channel_conversion() {
    let mut d = dialog();
    let token = d.token.clone();
    d.replace(vec!["broken.flac".into()], true);
    let request = plan(&mut d);
    d.finish_width(&token, &request, Err("FLAC unsupported".into()));
    assert!(d.channels_ready());
    d.channel_key("c");
    assert!(!d.channels_ready());
    assert_eq!(d.channel_error(), Some("FLAC unsupported"));
    d.channel_key("0");
    assert!(d.channels_ready());
}

#[test]
fn rapid_four_movie_switches_keep_only_the_running_and_latest_requests() {
    let permit = super::super::jobs::VIDEO.claim().unwrap();
    assert!(super::super::jobs::VIDEO.claim().is_none());
    let mut d = dialog();
    d.replace(
        ["a.mkv", "b.mp4", "c.mov", "d.webm"]
            .map(PathBuf::from)
            .into(),
        false,
    );
    d.mark(0);
    let running = d.plan_probe().unwrap().upgrade().unwrap();
    d.probing = Some(gpui::Task::ready(()));
    let mut previous = std::sync::Weak::<PathBuf>::new();
    for i in 1..4096 {
        d.mark((i - 1) % 4);
        assert!(d.plan_probe().is_none());
        assert!(
            previous.upgrade().is_none(),
            "discarded selection was retained"
        );
        d.mark(i % 4);
        assert!(d.plan_probe().is_none());
        let Audio::Loading(candidate) = &d.audio else {
            panic!("no pending choice")
        };
        previous = Arc::downgrade(candidate);
    }
    drop(permit);
    d.finish_probe(&running, Err("outdated".into()));
    let latest = d.plan_probe().unwrap();
    assert_eq!(latest.upgrade().unwrap().as_ref(), &d.choices[3]);
    assert!(super::super::jobs::VIDEO.claim().is_some());
    drop(d);
    assert!(latest.upgrade().is_none());
    assert!(previous.upgrade().is_none());
}

mod bwf;
mod jobs;

#[test]
fn ordinary_import_pins_a_completed_preview_without_waiting_for_a_pending_one() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("voice.wav");
    wave(&path, 1);
    let mut d = dialog();
    d.quality = None;
    d.stamped = false;
    d.replace(vec![path.clone()], true);
    let paths = plan(&mut d);
    assert!(d.channels_ready() && d.placement().can_submit());
    assert!(d.width.confirmed().is_none());
    let token = d.token.clone();
    let preview = Preview::inspect(&paths, d.rate, d.start, d.end).unwrap();
    d.finish_width(&token, &paths, Ok(preview));
    let native = d.width.confirmed().unwrap();
    d.quality = Some(Quality::High);
    let high = d.width.confirmed().unwrap();
    assert!(Arc::ptr_eq(&native, &high));
    drop(d);
    native.check(&paths).unwrap();
    let other = tmp.path().join("replacement.wav");
    wave(&other, 2);
    fs::rename(other, path).unwrap();
    assert!(native.check(&paths).is_err());
}
