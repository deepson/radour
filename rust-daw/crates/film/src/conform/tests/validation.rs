// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-06. Synthetic edits at the FilmCraft / linked stereo playlist boundary.
use super::{
    Arc, Cuts, Session, TICKS_PER_SECOND, Tick, call, clock, example, json, sequence, summary,
    ticks,
};
use filmcraft_project::Sequence;

fn timeline(s: &mut Session) -> &mut Sequence {
    let id = s.state.active_sequence.unwrap();
    Arc::make_mut(&mut s.project).sequence_mut(id).unwrap()
}

fn original(s: &mut Session) -> &mut filmcraft_project::MediaClip {
    let item = sequence(s).unwrap().video_tracks[0].items[0].item;
    Arc::make_mut(&mut s.project)
        .item_mut(item)
        .unwrap()
        .as_media_mut()
        .unwrap()
}

#[test]
fn negative_audio_is_rejected_before_rounding_or_saving() {
    let mut s = example();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("invalid.fcproj");
    let mut cuts = Cuts::default();
    for (start, offset) in [
        (Tick(-1), Tick::ZERO),
        (Tick::ZERO, Tick(-1)),
        (Tick::ZERO, Tick::MAX),
    ] {
        let c = &mut timeline(&mut s).audio_tracks[0].items[0];
        c.start = start;
        c.source_in = offset;
        let original = Arc::clone(&s.project);
        let request = json!({"edit":"split","frame":48048,"rate":48000,"path":path});
        assert!(cuts.edit(&mut s, &request).is_err());
        assert!(!path.exists());
        assert!(Arc::ptr_eq(&s.project, &original));
        assert!(cuts.past.is_empty() && cuts.future.is_empty());
    }
}

#[test]
fn picture_does_not_export_an_invalid_linked_cut() {
    let mut s = example();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("invalid.mp4");
    let q = timeline(&mut s);
    let frame = q.settings.frame_rate.tick_of(1);
    q.video_tracks[0].items[0].duration = frame;
    q.audio_tracks[0].items[0].duration = frame;
    q.audio_tracks[0].items[0].source_in = Tick(-1);
    assert!(call(&mut s, &json!({"op":"picture","path":path}), false).is_err());
    assert!(!path.exists());
}

#[test]
fn overlapping_lanes_and_subsample_audio_cannot_form_a_stereo_playlist() {
    let mut s = example();
    let q = timeline(&mut s);
    q.audio_tracks.push(q.audio_tracks[0].clone());
    assert!(summary(&s, 48000).is_err());
    let q = timeline(&mut s);
    q.audio_tracks.pop();
    q.audio_tracks[0].items[0].duration = Tick(1);
    assert!(summary(&s, 48000).is_err());
}

#[test]
fn linked_ranges_respect_a_day_at_high_rates() {
    let mut s = example();
    let day = Tick(86400 * TICKS_PER_SECOND);
    original(&mut s).info.duration = day;
    let q = timeline(&mut s);
    q.video_tracks[0].items[0].duration = day;
    q.audio_tracks[0].items[0].duration = day;
    let map = summary(&s, 768000).unwrap();
    assert_eq!(map["end"], 66_355_200_000i64);
    assert_eq!(map["audio"][0]["end"], map["end"]);
    timeline(&mut s).video_tracks[0].items[0].duration = day + Tick(TICKS_PER_SECOND);
    assert!(summary(&s, 768000).is_err());
}

#[test]
fn frame_addresses_reject_invalid_timebases_and_out_of_bounds_ticks() {
    let mut s = example();
    let q = timeline(&mut s);
    q.settings.frame_rate = filmcraft_time::FrameRate::FPS_29_97;
    let position = |n: i64| clock(q, &json!({"frame":n,"rate":48000}));
    for i in [2_500_001i64, 270_000_001] {
        let at = (i * 8008 + 2) / 5;
        let target = q.settings.frame_rate.tick_of(i);
        assert_eq!(position(at).unwrap(), target);
        assert!(position(at - 1).unwrap() < target);
        assert!(position(at + 1).unwrap() > target);
    }
    assert!(position(-1).is_err());
    assert_eq!(
        ticks(&json!({"frame":Tick::MAX.0,"rate":TICKS_PER_SECOND})).unwrap(),
        Tick::MAX
    );
    assert!(ticks(&json!({"frame":Tick::MAX.0+1,"rate":TICKS_PER_SECOND})).is_err());
    q.settings.frame_rate.den = 0;
    assert!(clock(q, &json!({"frame":1602,"rate":48000})).is_err());
}

#[test]
fn incomplete_source_metadata_cannot_publish_a_cut_list() {
    let mut s = example();
    original(&mut s).info.video = None;
    assert!(summary(&s, 48000).is_err());
}

#[test]
fn malformed_append_list_does_not_reset_the_edit_history() {
    let mut s = example();
    let mut cuts = Cuts::default();
    cuts.edit(&mut s, &json!({"edit":"split","frame":48048,"rate":48000}))
        .unwrap();
    assert!(
        cuts.edit(
            &mut s,
            &json!({"edit":"init","rate":48000,"append":{"path":"missing"}})
        )
        .is_err()
    );
    assert_eq!(cuts.past.len(), 1);
}

#[test]
fn linked_limits_cover_the_whole_playlist_and_append_list() {
    use super::{ClipId, check};
    let mut s = example();
    let q = timeline(&mut s);
    let frame = q.settings.frame_rate.tick_of(1);
    let mut v = q.video_tracks[0].items[0].clone();
    v.effects.clear();
    v.duration = frame;
    let mut a = q.audio_tracks[0].items[0].clone();
    a.effects.clear();
    a.duration = frame;
    let video = &mut q.video_tracks[0].items;
    let audio = &mut q.audio_tracks[0].items;
    video.clear();
    audio.clear();
    for i in 0..4096 {
        let start = q.settings.frame_rate.tick_of(i);
        v.id = ClipId(10_000 + i as u64);
        a.id = ClipId(20_000 + i as u64);
        v.start = start;
        a.start = start;
        video.push(v.clone());
        audio.push(a.clone());
    }
    assert_eq!(check(q).unwrap(), q.settings.frame_rate.tick_of(4096));
    let end = q.settings.frame_rate.tick_of(4096);
    v.start = end;
    q.video_tracks[0].items.push(v);
    assert!(check(q).is_err());
    q.video_tracks[0].items.pop();
    // 4096 pictures but 4097 valid, non-overlapping audio pieces.
    let half = Tick(frame.0 / 2);
    q.audio_tracks[0].items[4095].duration = half;
    a.start = end - half;
    a.duration = half;
    q.audio_tracks[0].items.push(a);
    assert!(check(q).is_err());

    let error = Cuts::default()
        .edit(
            &mut example(),
            &json!({"edit":"init", "rate":48000, "append": vec![json!({});32]}),
        )
        .unwrap_err();
    assert!(error.contains("32"), "{error}");
}

#[test]
fn audio_and_video_metadata_are_required_only_for_used_streams() {
    let mut s = example();
    let saved = original(&mut s).info.clone();
    for case in 0..7 {
        let info = &mut original(&mut s).info;
        *info = saved.clone();
        match case {
            0 => info.duration = Tick::ZERO,
            1 => info.duration = Tick(i64::MAX),
            2 => info.video.as_mut().unwrap().width = 0,
            3 => info.video.as_mut().unwrap().frame_rate.den = 0,
            4 => info.audio_streams[0].sample_rate = 0,
            5 => info.audio_streams[0].channels = 0,
            _ => info.audio_streams.clear(),
        }
        assert!(summary(&s, 48000).is_err(), "metadata case {case}");
    }
    timeline(&mut s).audio_tracks.clear();
    assert_eq!(summary(&s, 48000).unwrap()["audio"], json!([]));
}

#[test]
fn a_new_last_picture_can_be_shorter_than_audio_rounding() {
    let mut s = example();
    let rate = filmcraft_time::FrameRate::FPS_29_97;
    let edge = rate.tick_of(2);
    // The third insert starts at sample 6406.4 and splits at 9609.6.
    // The PCM offset is 9610 - 6406 = 3204, beyond the nominal source
    // duration of 3203.2 samples, inside the padded last program frame.
    let media = original(&mut s);
    media.info.duration = edge + Tick(1);
    media.info.start_timecode = None;
    let q = timeline(&mut s);
    q.settings.frame_rate = rate;
    for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        let c = t.items[0].clone();
        t.items = (0..3)
            .map(|i| {
                let mut item = c.clone();
                item.id = super::ClipId(c.id.0 + 100 * i as u64);
                item.start = rate.tick_of(i * 2);
                item.duration = if i == 2 { rate.tick_of(3) } else { edge };
                item
            })
            .collect();
    }
    let map = Cuts::default()
        .edit(&mut s, &json!({"edit":"split", "rate":48000, "frame":9610}))
        .unwrap();
    assert_eq!(map["video"][3]["in_ticks"], edge.0);
    assert_eq!(map["audio"][3]["offset"], 3204);
    assert_eq!(map["end"], 11211);
}

#[test]
fn opening_a_project_rejects_overlaps_before_preview() {
    let mut s = example();
    let temp = tempfile::tempdir().unwrap();
    let bad = temp.path().join("overlap.fcproj");
    let track = &mut timeline(&mut s).video_tracks[0];
    let mut c = track.items[0].clone();
    c.id = super::ClipId(777);
    track.items.push(c);
    call(&mut s, &json!({"op":"save","path":bad}), false).unwrap();
    assert!(super::open(bad.to_str().unwrap()).is_err());
}
