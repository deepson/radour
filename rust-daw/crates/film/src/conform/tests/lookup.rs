// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-06. Compare cut and trim lookups to an exhaustive half-open scan.
use super::{ClipId, MAX_CUTS, Span, Tick, cut_search, example, sequence, span_at};
use crate::trim_clip;
use std::time::Instant;

#[test]
fn lookup_at_every_insert_matches_linear_search() {
    let mut q = sequence(&example()).unwrap().clone();
    q.video_tracks.truncate(1);
    let clips = &mut q.video_tracks[0].items;
    let mut c = clips.pop().unwrap();
    c.effects.clear();
    let frame = q.settings.frame_rate.tick_of(1);
    let mut parts = Vec::new();
    let mut at = Tick::ZERO;
    for i in 0..MAX_CUTS {
        c.id = ClipId(i as u64 + 1);
        c.start = at;
        c.duration = q.settings.frame_rate.tick_of(2 + (i % 5) as i64);
        at = c.end();
        clips.push(c.clone());
        parts.push((c.start, at));
    }
    q.check().unwrap();
    // An odd stride visits each of the 4096 inserts once in seek order.
    let queries: Vec<_> = (0..parts.len())
        .map(|i| parts[(i * 2053) % parts.len()].0 + frame)
        .collect();
    let start = Instant::now();
    let reference: Vec<_> = queries
        .iter()
        .map(|&t| parts.iter().position(|&(a, b)| a <= t && t < b))
        .collect();
    let linear = start.elapsed();
    let start = Instant::now();
    let actual: Vec<_> = queries.iter().map(|&t| span_at(&parts, t)).collect();
    let selected = start.elapsed();
    let start = Instant::now();
    let trimmed: Vec<_> = queries
        .iter()
        .map(|&t| trim_clip(&q, t).map(|c| c.id.0 as usize - 1))
        .collect();
    let trim = start.elapsed();
    assert_eq!(actual, reference);
    assert_eq!(trimmed, reference);
    eprintln!(
        "{} seeks × {} inserts, scan {linear:?}, select {selected:?}, trim {trim:?}",
        queries.len(),
        parts.len()
    );
}

#[test]
fn lookup_preserves_gaps_and_track_priority_at_a_cut() {
    let parts: [Span; 3] = [
        (Tick(0), Tick(20)),
        (Tick(20), Tick(30)),
        (Tick(40), Tick(120)),
    ];
    for i in -1..=121 {
        let t = Tick(i);
        assert_eq!(
            span_at(&parts, t),
            parts.iter().position(|&(a, b)| a <= t && t < b)
        );
    }
    assert_eq!(span_at(&[], Tick::ZERO), None);
    let mut q = sequence(&example()).unwrap().clone();
    let mut a = q.video_tracks[0].clone();
    let mut b = a.clone();
    a.items[0].id = ClipId(10);
    a.items[0].start = Tick(10);
    a.items[0].duration = Tick(10);
    b.items[0].id = ClipId(11);
    b.items[0].duration = Tick(30);
    q.video_tracks = vec![a, b];
    let id = |t| trim_clip(&q, Tick(t)).map(|c| c.id.0);
    assert_eq!(id(0), None);
    assert_eq!(id(10), Some(11));
    assert_eq!(id(11), Some(10));
    assert_eq!(id(20), Some(11));
    assert_eq!(id(30), None);
}

#[test]
fn lookup_when_conforming_a_swap_needs_a_linear_number_of_comparisons() {
    let ends: Vec<_> = (1..=MAX_CUTS as i64).map(Tick).collect();
    let mut order: Vec<_> = (0..ends.len()).collect();
    order.swap(MAX_CUTS / 2, MAX_CUTS / 2 + 1);
    let mut comparisons = 0;
    {
        let mut from = cut_search(&ends, |&end| {
            comparisons += 1;
            end
        });
        for i in order {
            assert_eq!(from(Tick(i as i64)), i);
        }
    }
    eprintln!(
        "one swap in {} inserts, {comparisons} end comparisons per dense lane",
        ends.len()
    );
    assert!(comparisons <= 3 * ends.len());
}

#[test]
fn lookup_revisits_ranges_on_sparse_and_empty_tracks() {
    for ends in [vec![], vec![3], vec![1, 3, 7, 9, 20, 28]] {
        let mut from = cut_search(&ends, |&end| Tick(end));
        for t in [-1, 0, 1, 1, 2, 7, 3, 7, 20, 29, 25, 9, 0, 20] {
            let expected = ends.iter().position(|&b| b > t).unwrap_or(ends.len());
            assert_eq!(from(Tick(t)), expected);
        }
    }
}

#[test]
fn lookup_in_a_full_montage_keeps_picture_audio_gaps_and_cues_aligned() {
    use super::{Arc, Cuts, Session, call, captions, json, sample};
    let mut s = example();
    let id = s.state.active_sequence.unwrap();
    let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
    // Two frames per insert at 24000/1001 fps and 48 kHz. Audio spans
    // four inserts at a time, with every fourth group silent.
    const SAMPLES: usize = 4004;
    let fps = q.settings.frame_rate;
    let edge = |i: usize| fps.tick_of((2 * i) as i64);
    let sound = |i: usize| !(i / 4).is_multiple_of(4);
    let video = &mut q.video_tracks[0].items;
    let audio = &mut q.audio_tracks[0].items;
    let mut v = video.pop().unwrap();
    let mut a = audio.pop().unwrap();
    v.effects.clear();
    a.effects.clear();
    v.duration = edge(1);
    a.duration = edge(4);
    for i in 0..MAX_CUTS {
        v.id = ClipId(10_000 + i as u64);
        v.start = edge(i);
        v.source_in = edge(i % 32);
        video.push(v.clone());
        if i.is_multiple_of(4) && sound(i) {
            a.id = ClipId(20_000 + i as u64);
            a.start = v.start;
            a.source_in = v.source_in;
            audio.push(a.clone());
        }
    }
    let cut = MAX_CUTS / 2 - 1;
    let ms = sample(edge(cut), 1000);
    captions(
        &mut s,
        &json!([{"text":"Cue","start_ms":ms-10,"end_ms":ms+10}]),
        Tick::ZERO,
    )
    .unwrap();
    let map = Cuts::default()
        .edit(
            &mut s,
            &json!({"edit":"right","rate":48000,"frame":sample(edge(cut),48000)}),
        )
        .unwrap();
    let mut order: Vec<_> = (0..MAX_CUTS).collect();
    order.swap(cut, cut + 1);
    let mut pcm = map["audio"].as_array().unwrap().iter();
    assert_eq!(map["video"].as_array().unwrap().len(), MAX_CUTS);
    for (dst, &src) in order.iter().enumerate() {
        let start = dst * SAMPLES;
        let offset = (src % 32) * SAMPLES;
        let row = &map["video"][dst];
        assert_eq!(row["start"], start);
        assert_eq!(row["offset"], offset);
        if sound(src) {
            let item = pcm.next().unwrap();
            assert_eq!(item["start"], start);
            assert_eq!(item["end"], start + SAMPLES);
            assert_eq!(item["offset"], offset);
        }
    }
    assert!(pcm.next().is_none());
    let lines = map["captions"].as_array().unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["end_ms"], ms);
    assert_eq!(lines[1]["start_ms"], sample(edge(cut + 1), 1000));

    let mut reference = example();
    let frame = |session: &mut Session, n: usize| {
        call(
            session,
            &json!({"op":"frame","width":64,"rate":48000,"frame":n}),
            false,
        )
        .unwrap()
        .1
    };
    assert!(frame(&mut reference, 0) != frame(&mut reference, 31 * SAMPLES));
    for dst in [cut + 1, cut, cut + 2, cut - 1, MAX_CUTS - 1] {
        for delta in [0, SAMPLES - 1] {
            let actual = frame(&mut s, dst * SAMPLES + delta);
            let source = frame(&mut reference, (order[dst] % 32) * SAMPLES + delta);
            assert!(actual == source, "insert {dst}, sample {delta}");
        }
    }
}
