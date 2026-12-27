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
