// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Dialog, Preview, dialog, plan};
use daw_lab_audio::wave::{
    Encoding,
    writer::{Spec, WaveWriter},
};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn stamp(path: &Path, rate: u32, at: Option<u64>) -> PathBuf {
    let spec = Spec {
        channels: 1,
        rate,
        frames: 17,
        encoding: Encoding::I16,
        time_reference: at,
        tpdf_seed: None,
    };
    let mut writer = WaveWriter::new(fs::File::create_new(path).unwrap(), spec).unwrap();
    writer.write_interleaved(&[0.125; 17]).unwrap();
    writer.finish().unwrap();
    path.to_owned()
}

fn inspect(d: &mut Dialog, paths: Vec<PathBuf>) {
    d.replace(paths, true);
    let request = plan(d);
    let token = d.token.clone();
    let result = Preview::inspect(&request, d.rate, d.start, d.end).map_err(|e| e.to_string());
    d.finish_width(&token, &request, result);
}

#[test]
fn placement_preserves_selection_order_zero_large_times_and_half_frame_rounding() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, rate, at| stamp(&dir.path().join(name), rate, Some(at));
    let mut d = dialog();
    d.end = 1 << 34;
    d.replace(
        vec![
            file("a.wav", 48000, 790000),
            file("b.bwf", 44100, 110250),
            file("c.wav", 48000, 0),
            file("d.wav", 96000, (1 << 33) + 1),
        ],
        true,
    );
    let request = plan(&mut d);
    assert_eq!(d.status()["bwf_preview"]["state"], "loading");
    assert!(!d.placement().can_submit());
    d.stamped = false;
    assert!(d.status()["bwf_preview"].is_null());
    assert!(d.channels_ready() && d.placement().can_submit());
    d.stamped = true;
    let token = d.token.clone();
    d.finish_width(
        &token,
        &request,
        Ok(Preview::inspect(&request, d.rate, d.start, d.end).unwrap()),
    );
    assert_eq!(
        d.status()["bwf_preview"],
        json!({
            "state":"ready", "count":4, "positions":[790000,120000,0,4294967297i64],
            "first":0, "last":4294967297i64, "error":null
        })
    );
    assert!(d.placement().can_submit());
    assert!(d.status()["at"].is_null());
    assert!(
        d.placement()
            .hint(&d.note)
            .unwrap()
            .contains("0 … 4294967297")
    );
    d.target = 2;
    assert!(d.status()["bwf_preview"].is_null());
    d.target = 0;
    assert_eq!(d.status()["bwf_preview"]["first"], 0);
    d.channel_key("c");
    d.mark(0);
    let paths = plan(&mut d);
    let preview = Preview::inspect(&paths, d.rate, d.start, d.end).unwrap();
    d.finish_width(&token, &paths, Ok(preview));
    let hint = d.placement().hint(&d.note).unwrap();
    assert!(hint.contains("0 … 4294967297") && hint.contains("как в файле"));
    assert_eq!(d.status()["channel_mode"], "native");
}

#[test]
fn missing_ambiguous_malformed_and_overflowing_stamps_leave_playhead_import_available() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path();
    let valid = stamp(&folder.join("valid.wav"), 48000, Some(0));
    let mut d = dialog();
    let bytes = fs::read(&valid).unwrap();
    let start = bytes.windows(4).position(|w| w == b"bext").unwrap();
    let mut duplicate = bytes.clone();
    duplicate.splice(12..12, bytes[start..start + 610].iter().copied());
    let size = (duplicate.len() - 8) as u32;
    duplicate[4..8].copy_from_slice(&size.to_le_bytes());
    let mut damaged = bytes.clone();
    damaged[start + 8 + 346..start + 8 + 348].copy_from_slice(&3u16.to_le_bytes());
    let mut overflow = bytes.clone();
    overflow[start + 8 + 338..start + 8 + 346].copy_from_slice(&u64::MAX.to_le_bytes());
    let missing = stamp(&folder.join("none.wav"), 48000, None);
    for (name, data) in [
        ("missing.wav", fs::read(missing).unwrap()),
        ("duplicate.wav", duplicate),
        ("damaged.wav", damaged),
        ("overflow.wav", overflow),
    ] {
        let path = folder.join(name);
        fs::write(&path, data).unwrap();
        d.stamped = true;
        inspect(&mut d, vec![valid.clone(), path]);
        let status = d.status();
        assert_eq!(status["channel_probe"]["state"], "ready");
        assert_eq!(status["bwf_preview"]["state"], "error");
        assert!(
            status["bwf_preview"]["error"]
                .as_str()
                .unwrap()
                .contains(name)
        );
        assert!(status["bwf_preview"]["positions"].is_null());
        assert!(!d.placement().can_submit());
        assert_eq!(d.checked.len(), 2);
        d.stamped = false;
        assert!(d.channels_ready() && d.placement().can_submit());
        assert_eq!(d.status()["at"], 120000);
        assert!(d.status()["bwf_preview"].is_null());
    }
}

#[test]
fn range_limits_and_late_error_do_not_replace_the_current_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = dialog();
    let limit = (d.end + i64::from(d.rate) * 86400) as u64;
    let good = stamp(&dir.path().join("edge.wav"), 48000, Some(limit));
    let late = stamp(&dir.path().join("late.wav"), 48000, Some(limit + 1));
    d.replace(vec![late.clone()], true);
    let old = plan(&mut d);
    let token = d.token.clone();
    d.replace(vec![good.clone()], true);
    let latest = plan(&mut d);
    d.finish_width(
        &token,
        &old,
        Ok(Preview::inspect(&old, d.rate, d.start, d.end).unwrap()),
    );
    assert_eq!(d.status()["bwf_preview"]["state"], "loading");
    d.finish_width(
        &token,
        &latest,
        Ok(Preview::inspect(&latest, d.rate, d.start, d.end).unwrap()),
    );
    assert_eq!(d.status()["bwf_preview"]["positions"], json!([limit]));
    inspect(&mut d, vec![good, late]);
    assert!(!d.placement().can_submit());
    assert!(d.placement().hint(&d.note).unwrap().contains("late.wav"));
    d.start = 1;
    inspect(
        &mut d,
        vec![stamp(&dir.path().join("early.wav"), 48000, Some(0))],
    );
    assert!(!d.placement().can_submit());
    let basename = format!("{}-0123.wav", "Дубль".repeat(10));
    inspect(
        &mut d,
        vec![stamp(&dir.path().join(&basename), 48000, None)],
    );
    let hint = d.placement().hint(&d.note).unwrap();
    assert!(hint.contains("-0123.wav · нет метки BWF") && hint.chars().count() < 60);
    assert!(
        d.status()["bwf_preview"]["error"]
            .as_str()
            .unwrap()
            .starts_with(&basename)
    );
    d.replace(vec!["unknown.mp3".into()], true);
    d.plan_width();
    assert!(!d.placement().can_submit());
    assert!(d.placement().hint(&d.note).unwrap().contains("unknown.mp3"));
}

#[test]
fn drop_anchor_stays_on_the_actual_lane_and_switches_without_a_second_probe() {
    let dir = tempfile::tempdir().unwrap();
    // Two clock domains. All absolute times round to 1, but the
    // earliest file starts half a session frame before the other two.
    let paths = vec![
        stamp(&dir.path().join("late.wav"), 48000, Some(1)),
        stamp(&dir.path().join("first.wav"), 96000, Some(1)),
        stamp(&dir.path().join("same.wav"), 96000, Some(2)),
    ];
    let mut d = dialog();
    d.receive_drop(paths.clone(), Some(("other".into(), "Voice".into())), 808);
    let status = d.status();
    assert_eq!(status["from_drop"], true);
    assert_eq!(status["track"], "other");
    assert_eq!(status["at"], 808);
    assert_eq!(status["bwf"], false);
    assert_eq!(d.selected_paths(), paths);
    let request = plan(&mut d);
    assert!(!d.channels_ready());
    d.toggle_bwf(true);
    assert!(!d.placement().can_submit());
    let token = d.token.clone();
    let preview = Preview::inspect(&request, d.rate, d.start, d.end).unwrap();
    d.finish_width(&token, &request, Ok(preview));
    assert!(d.channels_ready() && d.placement().can_submit());
    let status = d.status();
    assert_eq!(status["bwf_relative"], true);
    assert_eq!(status["bwf_anchor"], 808);
    assert_eq!(status["bwf_preview"]["positions"], json!([809, 808, 809]));
    d.set_point(true);
    assert_eq!(d.status()["bwf_preview"]["positions"], json!([1, 0, 1]));
    d.toggle_bwf(false);
    assert_eq!(d.status()["bwf_preview"]["positions"], json!([1, 1, 1]));
    assert!(d.status()["bwf_anchor"].is_null());
    d.set_point(false);
    assert!(!d.stamped());
    assert_eq!(d.status()["at"], 808);
    d.toggle_bwf(true);
    d.toggle_bwf(true);
    assert!(!d.stamped());
}

#[test]
fn outside_session_origins_can_move_together_but_invalid_groups_never_become_ready() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = dialog();
    d.start = 100;
    let offset = 1u64 << 36;
    let paths = vec![
        stamp(&dir.path().join("late.wav"), 48000, Some(offset + 17)),
        stamp(&dir.path().join("early.wav"), 48000, Some(offset)),
    ];
    inspect(&mut d, paths);
    assert!(!d.placement().can_submit());
    d.toggle_bwf(true);
    assert_eq!(
        d.status()["bwf_preview"]["positions"],
        json!([120017, 120000])
    );
    d.set_point(true);
    assert_eq!(d.status()["bwf_preview"]["positions"], json!([117, 100]));
    d.mark(1);
    assert!(!d.placement().can_submit());
    d.receive_drop(vec!["bad.wav".into(), "other.wav".into()], None, 100);
    assert_eq!(d.dest(), "new");
    let request = plan(&mut d);
    let token = d.token.clone();
    d.finish_width(&token, &request, Err("bad.wav".into()));
    assert!(!d.channels_ready());
    assert_eq!(d.channel_error(), Some("bad.wav"));
    d.receive_drop(vec!["ok.wav".into(), "notes.mid".into()], None, 100);
    assert!(!d.channels_ready());
    assert!(d.channel_error().unwrap().contains("MIDI"));
}

#[test]
fn latin_and_cyrillic_shortcuts_preserve_the_anchor_and_only_apply_to_audio_lanes() {
    let mut d = dialog();
    d.receive_drop(vec!["first.wav".into(), "next.wav".into()], None, 312);
    for key in ["b", "B", "и", "И"] {
        d.audio_key(key, true);
        assert_eq!(d.anchor(), Some(312));
        d.audio_key(key, false);
        assert!(d.stamped());
        assert_eq!(d.anchor(), None);
        d.audio_key(key, false);
        assert!(!d.stamped());
    }
    d.target = 2;
    d.audio_key("И", true);
    d.target = 1;
    assert!(!d.stamped());
    d.replace(vec!["notes.mid".into()], true);
    d.audio_key("b", true);
    d.replace(vec!["voice.wav".into()], true);
    assert!(!d.stamped());
    d.audio_key("с", false);
    assert_eq!(d.status()["channel_mode"], "split");
}

#[test]
fn incompatible_drop_or_converter_can_be_corrected_in_the_dialog() {
    let mut d = dialog();
    d.receive_drop(vec!["audio.wav".into(), "text.txt".into()], None, 777);
    assert!(!d.channels_ready());
    d.replace(vec!["audio.wav".into(), "music.mp3".into()], true);
    assert!(!d.channels_ready());
    assert!(d.channel_error().unwrap().contains('Q'));
    d.quality = None;
    assert!(d.channels_ready());
    assert_eq!(d.at(), 777);
}
