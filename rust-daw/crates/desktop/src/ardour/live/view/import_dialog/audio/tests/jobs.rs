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
    d.finish_midi(Some((first, "stale".into())));
    assert!(d.summary.is_empty());
    drop(permit);
    let latest = d.plan_midi().unwrap().upgrade().unwrap();
    d.finish_midi(Some((latest, "fresh".into())));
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
