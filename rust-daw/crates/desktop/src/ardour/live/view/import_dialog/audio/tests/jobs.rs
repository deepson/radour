// SPDX-License-Identifier: GPL-3.0-or-later
use super::super::super::jobs::{HEADERS, MIDI};
use super::{Width, dialog, plan};
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
};

#[test]
fn old_picker_cannot_replace_a_newer_drop_or_selection() {
    let mut d = dialog();
    let old = d.begin_picker().unwrap();
    assert!(d.begin_picker().is_none());
    d.replace(vec!["dropped.wav".into()], true);
    let next = d.begin_picker().unwrap();
    assert!(!d.finish_picker(&old));
    assert!(d.finish_picker(&next));
    assert!(!d.finish_picker(&next));
    let before_mark = d.begin_picker().unwrap();
    d.mark(0);
    assert!(!d.finish_picker(&before_mark));
    let closed = d.begin_picker().unwrap();
    drop(d);
    let mut reopened = dialog();
    let current = reopened.begin_picker().unwrap();
    assert!(!reopened.finish_picker(&closed));
    assert!(reopened.finish_picker(&current));
}

#[test]
fn header_checks_keep_only_the_latest_of_4096_selections() {
    let permit = HEADERS.claim().unwrap();
    assert!(HEADERS.claim().is_none());
    let mut d = dialog();
    d.replace(
        (0..4096)
            .map(|i| PathBuf::from(format!("{i:04}.wav")))
            .collect(),
        false,
    );
    d.mark(0);
    let token = d.token.clone();
    let started = plan(&mut d);
    let mut previous = Weak::<Vec<PathBuf>>::new();
    for i in 1..4096 {
        d.mark(i - 1);
        d.mark(i);
        d.plan_width();
        assert!(d.checking_width.is_some());
        assert!(previous.upgrade().is_none());
        let Width::Loading(request) = &d.width else {
            panic!("no pending request")
        };
        previous = Arc::downgrade(request);
    }
    drop(permit);
    d.finish_width(&token, &started, Err("outdated".into()));
    assert_eq!(d.status()["channel_probe"]["state"], "loading");
    assert!(d.checking_width.is_none());
    assert_eq!(previous.upgrade().unwrap()[0], d.choices[4095]);
    for i in [3, 10, 0] {
        d.mark(i);
    }
    assert!(previous.upgrade().is_none());
    assert_eq!(
        d.selected_paths(),
        [0, 3, 10, 4095].map(|i| d.choices[i].clone())
    );
    let final_request = Arc::downgrade(&plan(&mut d));
    drop(d);
    assert!(final_request.upgrade().is_none());
    assert!(HEADERS.claim().is_some());
}

#[test]
fn midi_results_follow_a_request_not_just_the_path() {
    let permit = MIDI.claim().unwrap();
    assert!(MIDI.claim().is_none());
    let mut d = dialog();
    let paths = ["a.mid", "b.midi", "c.mid", "d.mid"]
        .map(PathBuf::from)
        .to_vec();
    d.replace(paths.clone(), false);
    let first = d.plan_midi().unwrap().upgrade().unwrap();
    d.inspecting = Some(gpui::Task::ready(()));
    let mut previous = Weak::<PathBuf>::new();
    for i in 1..=4096 {
        d.cursor = i % 4;
        assert!(d.plan_midi().is_none());
        assert!(previous.upgrade().is_none());
        previous = Arc::downgrade(d.inspected.as_ref().unwrap());
    }
    assert_eq!(previous.upgrade().unwrap(), first);
    assert!(!Arc::ptr_eq(&previous.upgrade().unwrap(), &first));
    d.finish_midi(Some((first, Err("stale".into()))));
    assert!(d.summary.is_empty());
    drop(permit);
    let latest = d.plan_midi().unwrap().upgrade().unwrap();
    d.finish_midi(Some((latest, Err("fresh".into()))));
    assert_eq!(d.summary, "fresh");
    assert!(d.plan_midi().is_none());
    d.replace(paths, false);
    let pending = d.plan_midi().unwrap();
    assert!(d.summary.is_empty());
    assert!(previous.upgrade().is_none());
    drop(d);
    assert!(pending.upgrade().is_none());
    assert!(MIDI.claim().is_some());
}

#[test]
fn midi_previews_keep_only_marked_files_and_detect_an_identical_replacement() {
    use crate::ardour::live::import_audio::midi_info;
    use std::fs;
    // Format 0, one controller event on channel 3, then end of track.
    let bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x08\0\xb2\x07\x40\x7f\xff\x2f\0";
    let tmp = tempfile::tempdir().unwrap();
    let paths = (0..18)
        .map(|i| tmp.path().join(format!("{i:02}.mid")))
        .collect::<Vec<_>>();
    for file in &paths {
        fs::write(file, bytes).unwrap();
    }
    let mut d = dialog();
    d.replace(paths.clone(), false);
    let mut previous = Weak::new();
    for i in 0..18 {
        if i < 16 {
            d.mark(i);
        } else {
            d.cursor = i;
        }
        let request = d.plan_midi().unwrap().upgrade().unwrap();
        let info = midi_info(&request).unwrap();
        d.finish_midi(Some((request, Ok(info))));
        assert!(d.summary.contains("Каналы 3"));
        assert_eq!(d.midi_views.len(), (i + 1).min(17));
        if i == 16 {
            previous = Arc::downgrade(d.midi_views.last().unwrap());
        }
    }
    assert!(previous.upgrade().is_none());
    for i in 0..512 {
        d.cursor = i % 16;
        assert!(d.plan_midi().is_none(), "reparsed an already checked file");
        assert!(d.summary.contains("480 PPQN"));
    }
    let selected = d.chosen_midi(&d.selected_paths());
    assert_eq!(selected.len(), 16);
    assert!(selected.iter().all(|p| p.check().is_ok()));
    let other = tmp.path().join("replacement.mid");
    fs::write(&other, bytes).unwrap();
    fs::rename(&other, &paths[2]).unwrap();
    assert_eq!(selected.iter().filter(|p| p.check().is_err()).count(), 1);
    let old = Arc::downgrade(&selected[2]);
    drop(selected);
    d.mark(2);
    assert!(old.upgrade().is_none());
    let request = d.plan_midi().unwrap().upgrade().unwrap();
    d.finish_midi(Some((request, Ok(midi_info(&paths[2]).unwrap()))));
    d.mark(2);
    let selected = d.chosen_midi(&d.selected_paths());
    assert_eq!(selected.len(), 16);
    assert!(selected.iter().all(|p| p.check().is_ok()));
    let held = Arc::downgrade(&selected[0]);
    drop(d);
    assert!(held.upgrade().is_some());
    drop(selected);
    assert!(held.upgrade().is_none());
}
