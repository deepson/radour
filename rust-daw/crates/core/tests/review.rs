// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_core::review::{FrameMap, Placement, Reason, Review, Visibility, sample_at};

fn demo() -> Review {
    serde_json::from_str(include_str!("../examples/review.json")).unwrap()
}

#[test]
fn same_source_two_cuts_exact_frames_samples_and_crop() {
    let r = demo().resolve().unwrap();
    assert!(r.unresolved.is_empty());
    assert_eq!(r.hits.len(), 2);
    let [a, b] = [&r.hits[0], &r.hits[1]];
    assert_eq!(a.frames, [17649, 17650]);
    assert_eq!(a.samples, [14119200, 14120000]);
    assert_eq!(a.visibility, Visibility::Full);
    assert_eq!(b.frames, [2017, 2018]);
    assert_eq!(b.samples, [1613600, 1614400]);
    assert_eq!(b.visibility, Visibility::Partial);
    assert_eq!(b.area, Some([0., 0.25, 0.5, 0.75]));
}

#[test]
fn scope_crop_and_half_open_cut() {
    let mut m = demo();
    m.anchor.only = Some(Placement {
        cut: "short".into(),
        insert: "b".into(),
    });
    m.anchor.area = Some([0., 0., 0.25, 0.5]);
    for frame in [54, 213] {
        m.anchor.frame = frame;
        let r = m.resolve().unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].visibility, Visibility::Hidden);
        assert_eq!(r.hits[0].area, None);
    }
    for frame in [53, 214] {
        m.anchor.frame = frame;
        let r = m.resolve().unwrap();
        assert!(r.hits.is_empty());
        assert_eq!(r.unresolved[0].reason, Reason::Trimmed);
    }
    m.cuts.pop();
    let r = m.resolve().unwrap();
    assert_eq!(r.unresolved[0].target, m.anchor.only);
    assert_eq!(r.unresolved[0].reason, Reason::Missing);
}

#[test]
fn repeated_frames_reverse_and_source_replacement_require_no_guessing() {
    let mut m = demo();
    let b = &mut m.cuts[1].inserts[0];
    b.map = FrameMap::Table(vec![102, 101, 100, 100, 99, 100]);
    b.length = 6;
    m.cuts[0].inserts[0].map = FrameMap::Unknown;
    let r = m.resolve().unwrap();
    assert_eq!(r.unresolved[0].reason, Reason::MapRequired);
    assert_eq!(
        r.hits.iter().map(|h| h.frames).collect::<Vec<_>>(),
        [[1973, 1975], [1976, 1977]]
    );
    m.cuts[1].inserts[0].version = "v2".into();
    let r = m.resolve().unwrap();
    assert!(r.hits.is_empty());
    assert_eq!(r.unresolved[1].reason, Reason::SourceChanged);
}

#[test]
fn recut_shifts_only_the_affected_use_and_round_trip_restores_its_anchor() {
    let mut m = demo();
    let before = m.resolve().unwrap();
    let saved = serde_json::to_vec(&m).unwrap();
    m.cuts[0].inserts[0].start -= 12;
    let after = m.resolve().unwrap();
    assert_eq!(before.hits[0].samples[0] - after.hits[0].samples[0], 9600);
    assert_eq!(before.hits[1], after.hits[1]);
    let restored: Review = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.resolve().unwrap(), before);
    assert_eq!(sample_at(42, [60, 1], 48000), Some(33600));
    assert_eq!(sample_at(24000, [24000, 1001], 44100), Some(44144100));
    assert_eq!(sample_at(1, [24000, 1001], 44100), Some(1839));
}

#[test]
fn reject_ambiguous_time_maps_and_identifiers_before_projecting() {
    let mut m = demo();
    m.cuts[1].inserts[0].map = FrameMap::Table(vec![100]);
    assert_eq!(m.resolve(), Err("wrong_map_length"));
    m.cuts[1].inserts[0].map = FrameMap::OneToOne { first: u64::MAX };
    assert_eq!(m.resolve(), Err("source_overflow"));
    m.cuts[1].inserts[0].map = FrameMap::Unknown;
    m.cuts[1].inserts[0].start = u64::MAX - 160;
    assert_eq!(m.resolve(), Err("time_overflow"));
    m.cuts[1].inserts[0].start = 0;
    let duplicate = m.cuts[1].inserts[0].clone();
    m.cuts[1].inserts.push(duplicate);
    assert_eq!(m.resolve(), Err("duplicate_insert"));
    m.cuts[1].id = "long".into();
    assert_eq!(m.resolve(), Err("invalid_cut"));
    m.anchor.area = Some([0., 0., f64::NAN, 1.]);
    assert!(m.resolve().is_err());
    assert_eq!(sample_at(u64::MAX, [1, u32::MAX], u32::MAX), None);
    assert_eq!(sample_at(0, [0, 1], 44100), None);
}
