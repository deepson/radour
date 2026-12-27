// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-08. Absolute frame edges at rates with a fractional FilmCraft tick period.
use super::{Arc, Cuts, Tick, example, include_last_frame, json, sequence};
use filmcraft_time::FrameRate;

#[test]
fn moving_an_insert_keeps_its_first_frame_and_cue_on_the_cut() {
    let mut s = example();
    let id = s.state.active_sequence.unwrap();
    let fps = FrameRate::new(29321, 1000);
    let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
    q.settings.frame_rate = fps;
    for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        t.items[0].duration = fps.tick_of(95);
    }
    let mut cuts = Cuts::default();
    cuts.edit(
        &mut s,
        &json!({"edit":"init","rate":48000,"captions":[
            {"start_ms":150,"end_ms":3500,"text":"Cue"}
        ]}),
    )
    .unwrap();
    for (edit, frame) in [("split", 8185), ("split", 47475), ("right", 8185)] {
        cuts.edit(&mut s, &json!({"edit":edit,"frame":frame,"rate":48000}))
            .unwrap();
    }
    let q = sequence(&s).unwrap();
    // Five frames, then 66, then 24. Adding separately rounded durations
    // starts the final piece a tick late, selecting picture 94 instead of 5.
    let at = fps.tick_of(71);
    for t in q.all_tracks().filter(|t| !t.items.is_empty()) {
        assert_eq!(t.items[1].end(), at);
        assert_eq!(t.items[2].start, at);
        assert_eq!(t.item_at(at).unwrap().source_in, fps.tick_of(5));
        assert_eq!(t.end(), fps.tick_of(95));
    }
    let cues = &q.caption_tracks[0].captions;
    assert_eq!(cues[1].end(), at);
    assert_eq!(cues[2].start, at);
    assert_eq!(cues[0].start, Tick::from_units(150, 1000));
}

#[test]
fn importing_a_full_last_picture_does_not_repeat_it_for_one_tick() {
    let mut s = example();
    let fps = FrameRate::new(29321, 1000);
    let id = s.state.active_sequence.unwrap();
    let item = sequence(&s).unwrap().video_tracks[0].items[0].item;
    let project = Arc::make_mut(&mut s.project);
    project
        .item_mut(item)
        .unwrap()
        .as_media_mut()
        .unwrap()
        .info
        .duration = fps.tick_of(20) - Tick(1);
    let q = project.sequence_mut(id).unwrap();
    q.settings.frame_rate = fps;
    for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        t.items[0].start = fps.tick_of(60);
        t.items[0].duration = fps.tick_of(20);
        assert_eq!(t.end(), fps.tick_of(80) + Tick(1));
    }
    include_last_frame(&mut s, item.0).unwrap();
    for t in sequence(&s)
        .unwrap()
        .all_tracks()
        .filter(|t| !t.items.is_empty())
    {
        assert!(t.item_at(fps.tick_of(80)).is_none());
        assert_eq!(t.end(), fps.tick_of(80));
    }
}
