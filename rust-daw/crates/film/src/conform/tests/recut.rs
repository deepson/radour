// SPDX-License-Identifier: GPL-3.0-or-later
//! Linked edits use a synthetic source with identifiable PCM ramp values.
//! Exercise the in-process timeline only, without playback or an encoder.
use super::{
    Arc, Cuts, Session, Tick, Value, call, example, frame_request, json, open, sequence, summary,
};
use filmcraft_time::FrameRate;

const FPS: FrameRate = FrameRate::FPS_29_97;

fn source(frames: i64) -> Session {
    source_at(frames, FPS)
}
fn source_at(frames: i64, fps: FrameRate) -> Session {
    let mut s = example();
    let id = s.state.active_sequence.unwrap();
    let item = sequence(&s).unwrap().video_tracks[0].items[0].item;
    let project = Arc::make_mut(&mut s.project);
    // Simulate a very short last picture in a VFR source.
    project
        .item_mut(item)
        .unwrap()
        .as_media_mut()
        .unwrap()
        .info
        .duration = fps.tick_of(frames - 1) + Tick(1);
    let q = project.sequence_mut(id).unwrap();
    q.settings.frame_rate = fps;
    for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        t.items[0].duration = fps.tick_of(frames);
    }
    s
}

fn sample(i: i64, rate: i64) -> i64 {
    (i * rate * 1001 + 15_000) / 30_000
}

fn edit(cuts: &mut Cuts, s: &mut Session, op: &str, i: i64, rate: i64) -> Value {
    cuts.edit(s, &json!({"edit":op,"frame":sample(i,rate),"rate":rate}))
        .unwrap()
}

fn three() -> (Session, Cuts) {
    let mut s = source(3);
    let mut cuts = Cuts::default();
    for i in [1, 2] {
        edit(&mut cuts, &mut s, "split", i, 48000);
    }
    (s, cuts)
}

fn ramp(map: &Value, first: usize) -> Vec<i64> {
    map["audio"]
        .as_array()
        .unwrap()
        .iter()
        .skip(first)
        .flat_map(|c| {
            let offset = c["offset"].as_i64().unwrap();
            let size = c["end"].as_i64().unwrap() - c["start"].as_i64().unwrap();
            offset..offset + size
        })
        .collect()
}

#[test]
fn moving_a_neighbour_cannot_drop_pcm_inside_an_uncut_source_run() {
    let (mut s, mut cuts) = three();
    let q = sequence(&s).unwrap();
    assert!(q.video_tracks[0].items[0].link.is_some());
    // A B C -> A C B -> C A B. A now has 1601 samples instead of 1602.
    edit(&mut cuts, &mut s, "left", 2, 48000);
    let moved = edit(&mut cuts, &mut s, "left", 1, 48000);
    assert_eq!(moved["audio"][2]["offset"], 1601);
    assert!(ramp(&moved, 1).into_iter().eq(0..3203));
    // Back to A B C. The former correction must not duplicate a sample.
    edit(&mut cuts, &mut s, "right", 0, 48000);
    let restored = edit(&mut cuts, &mut s, "right", 1, 48000);
    assert!(ramp(&restored, 0).into_iter().eq(0..4805));
}

#[test]
fn a_repeated_recut_cannot_accumulate_offsets_in_a_restored_run() {
    let mut s = source(4);
    let mut cuts = Cuts::default();
    for i in [1, 2, 3] {
        edit(&mut cuts, &mut s, "split", i, 48000);
    }
    // Move D to the front, then move A across B C and back again.
    for i in [3, 2, 1, 2, 3, 3, 2] {
        edit(&mut cuts, &mut s, "left", i, 48000);
    }
    let map = summary(&s, 48000).unwrap();
    assert_eq!(map["video"][1]["offset"], 0);
    assert_eq!(map["audio"][3]["offset"], 3203);
    assert!(
        ramp(&map, 1)
            .into_iter()
            .eq(0..sample(4, 48000) - sample(1, 48000))
    );
}

#[test]
fn each_permutation_keeps_the_picture_and_pcm_of_each_continuous_run() {
    use super::conform;
    for fps in [FPS, FrameRate::FPS_23_976, FrameRate::new(29_321, 1000)] {
        let edges = [0, 1, 4, 9, 2_000_001];
        let mut s = source_at(edges[4], fps);
        let sample = |n: i64, rate: i64| (n * rate * fps.den + fps.num / 2) / fps.num;
        let mut order = [0, 1, 2, 3];
        let len = |i: usize| edges[i + 1] - edges[i];
        for &i in &edges[1..4] {
            conform(
                &mut s,
                &json!({"edit":"split","frame":sample(i,48000),"rate":48000}),
                48000,
            )
            .unwrap();
        }
        // Adjacent swaps visit all 24 permutations, then return to ABCD.
        let mut seen = std::collections::HashSet::new();
        for (step, i) in [3, 2, 1, 3, 1, 2, 3, 1]
            .into_iter()
            .cycle()
            .take(24)
            .enumerate()
        {
            let rate = [44100, 48000, 96000, 192000][step % 4];
            let at = order[..i].iter().copied().map(len).sum();
            conform(
                &mut s,
                &json!({"edit":"left","frame":sample(at,rate),"rate":rate}),
                rate as u64,
            )
            .unwrap();
            order.swap(i - 1, i);
            assert!(seen.insert(order));
            let map = summary(&s, rate as u64).unwrap();
            let mut start = 0;
            let mut offset = 0;
            for (dst, &src) in order.iter().enumerate() {
                if dst == 0 || order[dst - 1] + 1 != src {
                    offset = sample(edges[src], rate);
                }
                let end = start + len(src);
                let a = &map["audio"][dst];
                assert_eq!(a["start"], sample(start, rate));
                assert_eq!(a["end"], sample(end, rate));
                assert_eq!(map["video"][dst]["offset"], sample(edges[src], rate));
                assert_eq!(a["offset"], offset, "{fps:?} {order:?} {rate} piece {src}");
                offset += sample(end, rate) - sample(start, rate);
                start = end;
            }
        }
        assert_eq!(order, [0, 1, 2, 3]);
    }
}

#[test]
fn a_sample_rate_change_during_a_recrop_does_not_leave_the_old_pcm_phase() {
    let mut s = source(3);
    let mut cuts = Cuts::default();
    edit(&mut cuts, &mut s, "split", 1, 48000);
    // Model a fresh insert at 1602: its audio and video both begin at
    // source zero. The first piece occupies [1602, 3203) in the playlist.
    let id = s.state.active_sequence.unwrap();
    let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
    for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        t.items[1].source_in = Tick::ZERO;
    }
    let split = edit(&mut cuts, &mut s, "split", 2, 48000);
    assert_eq!(split["audio"][2]["offset"], 1601);
    // Removing the leading clip at a different rate leaves a continuous
    // source run. Doubling a 48 kHz offset here loses a sample at 96 kHz.
    let recut = edit(&mut cuts, &mut s, "remove", 0, 96000);
    assert_eq!(recut["audio"][1]["offset"], 3203);
    assert!(ramp(&recut, 0).into_iter().eq(0..sample(2, 96000)));
}

#[test]
fn the_previous_split_can_be_nearly_one_sample_off_at_44100() {
    let mut s = source(20);
    let mut cuts = Cuts::default();
    edit(&mut cuts, &mut s, "split", 16, 44100);
    let id = s.state.active_sequence.unwrap();
    let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
    for t in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        t.items[1].source_in = Tick::ZERO;
    }
    // The correction here is -0.94 samples at 44.1 kHz, slightly
    // longer than a full sample at the sequence default of 48 kHz.
    let split = edit(&mut cuts, &mut s, "split", 18, 44100);
    assert_eq!(split["audio"][2]["offset"], 2942);
    let recut = edit(&mut cuts, &mut s, "remove", 0, 96000);
    assert_eq!(recut["audio"][1]["offset"], 6406);
}

#[test]
fn keep_independent_audio_offsets_and_discontinuous_pictures() {
    for slip in [-1, 0, 1, 10] {
        let (mut s, mut cuts) = three();
        let id = s.state.active_sequence.unwrap();
        let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
        let b = &mut q.audio_tracks[0].items[1];
        if slip == 0 {
            b.link = None;
        } else if slip == -1 {
            // Deliberate one-sample slip on the host grid. It resembles
            // a split correction but does not fit the old playlist.
            b.source_in = Tick::from_units(sample(1, 48000) - 1, 48000);
        } else {
            b.source_in += Tick::from_units(slip, 48000);
        }
        let first = edit(&mut cuts, &mut s, "left", 2, 48000);
        // A -> C is a jump over B in the original picture.
        assert_eq!(first["audio"][1]["offset"], sample(2, 48000));
        assert_eq!(first["audio"][2]["offset"], sample(1, 48000) + slip);
        let moved = edit(&mut cuts, &mut s, "left", 1, 48000);
        assert_eq!(moved["audio"][2]["offset"], sample(1, 48000) + slip);
    }
}

#[test]
fn reopening_a_recut_append_restores_the_same_audio_at_the_new_rate() {
    let dir = tempfile::tempdir().unwrap();
    let before = dir.path().join("split.fcproj");
    let path = dir.path().join("recut.fcproj");
    let other = dir.path().join("second.mp4");
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/grid.mp4"),
        &other,
    )
    .unwrap();
    let mut s = example();
    let mut cuts = Cuts::default();
    cuts.edit(
        &mut s,
        &json!({"edit":"init","rate":44100,"append":[{"path":other}]}),
    )
    .unwrap();
    // 24000/1001 fps. The first frame in the appended piece contains
    // 1840 samples at 44.1 kHz because the insert starts at frame 96.
    let split = cuts
        .edit(
            &mut s,
            &json!({"edit":"split","frame":178416,"rate":44100,"path":before}),
        )
        .unwrap();
    assert_eq!(split["audio"][2]["offset"], 1840);
    // No history or host-rate hints survive this reopen.
    let mut s = open(before.to_str().unwrap()).unwrap();
    let mut cuts = Cuts::default();
    let status = edit(&mut cuts, &mut s, "status", 0, 96000);
    assert_eq!(status["audio"][2]["offset"], 4005);
    let recut = cuts
        .edit(
            &mut s,
            &json!({"edit":"remove","frame":0,"rate":96000,"path":path}),
        )
        .unwrap();
    assert_eq!(recut["audio"][1]["offset"], 4004);
    let saved = open(path.to_str().unwrap()).unwrap();
    assert_eq!(summary(&saved, 96000).unwrap()["audio"], recut["audio"]);
    let undo = edit(&mut cuts, &mut s, "undo", 0, 96000);
    assert_eq!(undo["audio"], status["audio"]);
    assert_eq!(summary(&s, 44100).unwrap()["audio"], split["audio"]);
    let redo = edit(&mut cuts, &mut s, "redo", 0, 96000);
    assert_eq!(redo["audio"], recut["audio"]);
}

#[test]
fn short_dialogue_survives_when_its_two_fragments_move_apart() {
    let mut s = source(3);
    let mut cuts = Cuts::default();
    let initial = cuts
        .edit(
            &mut s,
            &json!({"edit":"init","rate":48000,"captions":[
                {"actor":"A","text":"X","start_ms":33,"end_ms":34}
            ]}),
        )
        .unwrap();
    for i in [1, 2] {
        edit(&mut cuts, &mut s, "split", i, 48000);
    }
    assert_eq!(summary(&s, 48000).unwrap()["captions"], initial["captions"]);
    let moved = edit(&mut cuts, &mut s, "right", 1, 48000);
    // Neither end rounds to a different millisecond from its own start.
    // The desktop and subtitle exporter ignore such empty entries.
    let cues = moved["captions"].as_array().unwrap();
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0], initial["captions"][0]);
    assert_eq!(cues[1]["start_ms"], 67);
    assert_eq!(cues[1]["end_ms"], 68);
    for c in cues {
        assert!(
            c["end_ms"].as_i64().unwrap() > c["start_ms"].as_i64().unwrap(),
            "{c}"
        );
        assert_eq!(c["actor"], "A");
        assert_eq!(c["text"], "X");
    }
    assert_eq!(summary(&s, 44100).unwrap()["captions"], moved["captions"]);
    for _ in 0..3 {
        edit(&mut cuts, &mut s, "undo", 0, 44100);
    }
    assert_eq!(summary(&s, 44100).unwrap()["captions"], initial["captions"]);
    for _ in 0..3 {
        edit(&mut cuts, &mut s, "redo", 0, 48000);
    }
    assert_eq!(summary(&s, 48000).unwrap()["captions"], moved["captions"]);
}

#[test]
fn captions_use_the_same_rational_edge_as_the_picture() {
    // The true period is just below 33.5 ms. Rounding it up to a
    // FilmCraft tick lands exactly on 33.5 and falsely rounds to 34.
    let fps = FrameRate::new(3_880_597_403, 130_000_013);
    let mut s = source_at(3, fps);
    let mut cuts = Cuts::default();
    cuts.edit(
        &mut s,
        &json!({"edit":"init","rate":48000,"captions":[
            {"text":"A","start_ms":0,"end_ms":70}
        ]}),
    )
    .unwrap();
    let map = cuts
        .edit(&mut s, &json!({"edit":"split","rate":48000,"frame":1608}))
        .unwrap();
    assert_eq!(map["captions"][0]["end_ms"], 33);
    assert_eq!(map["captions"][1]["start_ms"], 33);
}

#[test]
fn a_one_tick_fragment_stays_inside_the_moved_picture() {
    // A picture ends one tick after 33 ms. The next one is one tick
    // shorter, so reusing the start offset verbatim erases the fragment.
    let fps = FrameRate::new(3_880_000_303, 128_040_010);
    assert_eq!(fps.tick_of(1), Tick::from_units(33, 1000) + Tick(1));
    let mut s = source_at(3, fps);
    let mut cuts = Cuts::default();
    cuts.edit(
        &mut s,
        &json!({"edit":"init","rate":48000,"captions":[
            {"text":"A","start_ms":33,"end_ms":34}
        ]}),
    )
    .unwrap();
    cuts.edit(&mut s, &json!({"edit":"split","rate":48000,"frame":1584}))
        .unwrap();
    let map = cuts
        .edit(&mut s, &json!({"edit":"right","rate":48000,"frame":0}))
        .unwrap();
    let cues = &sequence(&s).unwrap().caption_tracks[0].captions;
    assert_eq!(cues[1].duration, Tick(1));
    assert_eq!(cues[1].end(), fps.tick_of(3));
    assert_eq!(map["captions"][1]["end_ms"], 100);
    cuts.edit(&mut s, &json!({"edit":"right","rate":44100,"frame":0}))
        .unwrap();
    let cues = &sequence(&s).unwrap().caption_tracks[0].captions;
    assert_eq!(cues[0].start, Tick::from_units(33, 1000));
    assert_eq!(cues[0].end(), fps.tick_of(1));
    assert_eq!(cues[1].start, cues[0].end());
    assert_eq!(cues[1].end(), Tick::from_units(34, 1000));
}

#[test]
fn long_seek_at_the_last_vfr_picture_and_empty_frame_after_a_cut() {
    let n = 2_500_001;
    let mut s = source(n);
    let mut cuts = Cuts::default();
    for rate in [44100, 48000, 96000, 192000] {
        let q = sequence(&s).unwrap();
        let at = |sample| {
            let time = frame_request(q, &json!({"frame":sample,"rate":rate}))
                .unwrap()
                .0;
            q.video_tracks[0]
                .item_at(FPS.snap(time))
                .map(|c| c.source_time_at(FPS.snap(time)))
        };
        assert_eq!(at(sample(n, rate)), None);
        assert_eq!(at(sample(n, rate) - 1), Some(FPS.tick_of(n - 1)));
        assert_eq!(at(sample(n - 1, rate)), Some(FPS.tick_of(n - 1)));
        assert_eq!(at(sample(n - 1, rate) - 1), Some(FPS.tick_of(n - 2)));
    }
    let tail = edit(&mut cuts, &mut s, "in", n - 1, 48000);
    assert_eq!(tail["end"], sample(1, 48000));
    let q = sequence(&s).unwrap();
    let t = &q.video_tracks[0];
    assert_eq!(t.item_at(Tick::ZERO).unwrap().source_in, FPS.tick_of(n - 1));
    assert!(t.item_at(FPS.tick_of(1)).is_none());
}

#[test]
fn scrubbing_across_an_isolated_final_picture_matches_the_source_and_blank() {
    let frame = |s: &mut Session, pos: i64, rate: i64| {
        call(
            s,
            &json!({"op":"frame","width":48,"frame":pos,"rate":rate}),
            false,
        )
        .unwrap()
        .1
    };
    // Read the supplied synthetic grid in-process. The sequence has 120
    // program frames at 29.97 fps, the media itself runs at 23.976 fps.
    let mut s = source(120);
    let mut cuts = Cuts::default();
    let first = frame(&mut s, 0, 48000);
    let last = frame(&mut s, sample(120, 48000) - 1, 48000);
    let blank = frame(&mut s, sample(120, 48000), 48000);
    assert!(first != last && last != blank && first != blank);
    edit(&mut cuts, &mut s, "split", 119, 48000);
    edit(&mut cuts, &mut s, "left", 119, 44100);
    for rate in [44100, 48000, 96000] {
        assert!(frame(&mut s, sample(1, rate), rate) == first);
        assert!(frame(&mut s, sample(1, rate) - 1, rate) == last);
    }
    edit(&mut cuts, &mut s, "remove", 1, 96000);
    for rate in [96000, 48000, 44100] {
        assert!(frame(&mut s, sample(1, rate), rate) == blank);
        assert!(frame(&mut s, sample(1, rate) - 1, rate) == last);
        assert!(frame(&mut s, 0, rate) == last);
    }
}
