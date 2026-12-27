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

#[test]
fn the_review_clock_represents_each_frame_exactly() {
    use super::{TICKS_PER_SECOND, call, summary};
    let mut s = example();
    let id = s.state.active_sequence.unwrap();
    for fps in [
        FrameRate::FPS_29_97,
        FrameRate::new(60000, 2002),
        FrameRate::new(29321, 1000),
    ] {
        let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
        q.settings.frame_rate = fps;
        for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
            t.items[0].duration = fps.tick_of(95);
        }
        let map = summary(&s, 48000).unwrap();
        let period = map["frame_ticks"].as_i64().unwrap();
        let scale = map["ticks_per_second"].as_i64().unwrap();
        assert_eq!(
            i128::from(scale) * i128::from(fps.den),
            i128::from(period) * i128::from(fps.num)
        );
        assert_eq!(map["video"][0]["duration_ticks"], 95 * period);
        assert_eq!(map["audio"][0]["duration_ticks"], 95 * period);
        if fps.num == 29321 {
            assert_ne!(scale, TICKS_PER_SECOND);
        } else {
            assert_eq!(scale, TICKS_PER_SECOND);
            assert_eq!(period, 8_475_667_200);
        }
        for i in [1, 5, 71, 94] {
            let at = (i * 48000 * fps.den + fps.num / 2) / fps.num;
            let (answer, _) = call(
                &mut s,
                &json!({"op":"frame","width":32,"frame":at,"rate":48000}),
                false,
            )
            .unwrap();
            assert_eq!(answer["ticks"], i * period);
        }
    }
}

#[test]
fn an_exact_half_sample_must_not_be_crossed_by_rounding_a_tick_up() {
    use super::{clock, summary};
    let mut s = example();
    let id = s.state.active_sequence.unwrap();
    let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
    let fps = FrameRate::new(4_000_000_003, 130_000_000);
    q.settings.frame_rate = fps;
    let edge = fps.tick_of(721_154);
    for tr in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        tr.items[0].duration = edge;
    }
    // The true edge is at sample 18000003826.499997..., whereas the first
    // representable FilmCraft tick lies on the other side of the midpoint.
    let at = 18_000_003_826i64;
    let request = |frame| clock(q, &json!({"frame":frame,"rate":768000})).unwrap();
    assert!(request(at - 1) < edge);
    assert_eq!(request(at), edge);
    assert!(request(at + 1) > edge);
    let status = summary(&s, 768000).unwrap();
    assert_eq!(status["end"], at);
    assert_eq!(status["audio"][0]["end"], at);
    assert_eq!(status["video"][0]["end"], at);
}

#[test]
fn clock_bounds_hold_for_the_last_representable_frame() {
    use super::{TICKS_PER_SECOND, Timebase};
    let mut s = example();
    let id = s.state.active_sequence.unwrap();
    let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
    for fps in [
        FrameRate::new(29_321, 1000),
        FrameRate::new(4_000_000_003, 130_000_000),
        FrameRate::new(1, 9_000_000),
        FrameRate::new(1000, 1),
    ] {
        q.settings.frame_rate = fps;
        let clock = Timebase::new(q).unwrap();
        let n = fps.frame_at(Tick::MAX);
        let last = fps.tick_of(n);
        let reported = clock.ticks(last).unwrap();
        assert_eq!(reported, n.checked_mul(clock.period).unwrap());
        assert!(clock.ticks(last - Tick(1)).unwrap() < reported);
        assert!(clock.ticks(Tick::MAX).unwrap() >= reported);
        assert_eq!(clock.ticks(Tick::ZERO).unwrap(), 0);
        assert!(clock.ticks(Tick(-1)).is_err());
        assert!(clock.ticks(Tick::MAX + Tick(1)).is_err());
        assert!(clock.sample(last, u64::MAX).is_err());
        assert!(clock.sample(last, 0).is_err());
        let exact = (i128::from(n) * i128::from(fps.den) * 768000 + i128::from(fps.num / 2))
            / i128::from(fps.num);
        assert_eq!(i128::from(clock.sample(last, 768000).unwrap()), exact);
    }
    for (num, den) in [(0, 1), (1, 0), (1, 9_100_000), (i64::MAX, TICKS_PER_SECOND)] {
        q.settings.frame_rate = FrameRate { num, den };
        assert!(Timebase::new(q).is_err());
    }
}
