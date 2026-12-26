#[path = "../examples/midi_roll/demo.rs"]
mod demo;
use daw_lab_core::midi::{Edit, Error, Grid, Pattern, PianoRoll, RollNote, Tempo};
use demo::demo;

fn single(data: &[u8]) -> Vec<u8> {
    let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    bytes.extend((data.len() as u32).to_be_bytes());
    bytes.extend(data);
    bytes
}

fn note() -> RollNote {
    RollNote {
        track: 0,
        start: 60,
        length: 120,
        channel: 15,
        key: 127,
        velocity: 127,
        release: 1,
    }
}
const GRID: Grid = Grid {
    step: 480,
    swing: 75,
    strength: 100,
    threshold: 0,
};

fn events(roll: &PianoRoll<'_>) -> Vec<(usize, u64, Vec<u8>)> {
    let mut out = vec![];
    roll.visit_events(|i, t, data| out.push((i, t, data.to_vec())));
    out
}

fn check_reopen(roll: &PianoRoll<'_>) {
    let bytes = roll.smf().unwrap();
    let reopened = PianoRoll::read(&bytes).unwrap();
    assert_eq!(events(roll), events(&reopened));
    assert_eq!(reopened.smf().unwrap(), bytes);
    assert_eq!(reopened.notes().len(), roll.notes().len());
    assert_eq!(
        reopened.tempo_map().points().collect::<Vec<_>>(),
        roll.tempo_map().points().collect::<Vec<_>>()
    );
}

#[test]
fn existing_pattern_bridge() {
    let pattern = Pattern::demo();
    let bytes = pattern.smf().unwrap();
    let roll = PianoRoll::read(&bytes).unwrap();
    assert_eq!(
        (roll.format(), roll.ppqn(), roll.track_count()),
        (0, 480, 1)
    );
    assert_eq!(roll.notes().len(), pattern.notes.len());
    for (n, p) in roll.notes().values().zip(&pattern.notes) {
        assert_eq!(
            (n.start, n.length, n.key, n.velocity),
            (120 * u64::from(p.step), 108, p.note, 96)
        );
        assert_eq!(
            n.channel,
            if matches!(p.note, 36 | 38 | 42 | 46) {
                9
            } else {
                0
            }
        );
    }
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn group_roundtrip_and_history() {
    let bytes = demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    assert_eq!(roll.smf().unwrap(), bytes);
    assert_eq!(
        (roll.format(), roll.ppqn(), roll.track_count()),
        (1, 1920, 3)
    );
    let ids: Vec<_> = roll.notes().keys().copied().collect();
    assert_eq!(ids.len(), 8);
    let untouched = events(&roll)
        .into_iter()
        .filter(|(i, _, _)| *i == 2)
        .collect::<Vec<_>>();
    let new = roll
        .apply(&[
            Edit::Set(
                ids[0],
                RollNote {
                    track: 1,
                    start: 461,
                    length: 677,
                    channel: 15,
                    key: 0,
                    velocity: 1,
                    release: 127,
                },
            ),
            Edit::Delete(ids[3]),
            Edit::Quantize {
                ids: ids[..3].to_vec(),
                start: Some(GRID),
                end: None,
            },
            Edit::Insert(RollNote {
                track: 1,
                start: 6000,
                ..note()
            }),
            Edit::SetTempo {
                tick: 1920,
                micros_per_quarter: 625000,
            },
            Edit::SetTempo {
                tick: 5760,
                micros_per_quarter: 333333,
            },
        ])
        .unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!(roll.notes()[&new[0]].start, 6000);
    for id in &ids[..3] {
        assert_eq!(roll.notes()[id].start, 600);
    }
    assert_eq!(roll.notes()[&ids[0]].length, 677);
    assert!(!roll.notes().contains_key(&ids[3]));
    let after = events(&roll);
    assert!(after.contains(&(1, 600, vec![0x9f, 0, 1])));
    assert!(after.contains(&(1, 1277, vec![0x8f, 0, 127])));
    assert!(after.contains(&(1, 6120, vec![0xff, 0x2f, 0])));
    assert_eq!(
        after
            .into_iter()
            .filter(|(i, _, _)| *i == 2)
            .collect::<Vec<_>>(),
        untouched
    );
    let changed = roll.smf().unwrap();
    // Independent typed decoder, including original trailing silence on drums.
    let parsed = midly::Smf::parse(&changed).unwrap();
    assert_eq!(parsed.tracks.len(), 3);
    assert_eq!(
        parsed.tracks[2]
            .iter()
            .map(|e| e.delta.as_int())
            .sum::<u32>(),
        5760
    );
    check_reopen(&roll);
    assert!(roll.undo());
    assert!(!roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
    assert!(roll.apply(&[]).unwrap().is_empty());
    assert_eq!(
        roll.apply(&[Edit::Delete(ids[0]), Edit::Delete(ids[0])]),
        Err(Error::MissingNote)
    );
    assert_eq!(roll.smf().unwrap(), bytes);
    assert!(roll.redo());
    assert_eq!(roll.smf().unwrap(), changed);
    assert!(roll.undo());
    let replacement = roll.apply(&[Edit::Insert(note())]).unwrap();
    assert_ne!(replacement, new);
    assert!(!roll.redo());
    assert_eq!(roll.apply(&[Edit::Delete(new[0])]), Err(Error::MissingNote));
}

#[test]
fn tempo_map_frames_and_duplicates() {
    let bytes = demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let map = roll.tempo_map();
    for (tick, frame) in [
        (0, 0),
        (1920, 24000),
        (2880, 42000),
        (3840, 60000),
        (5760, 79200),
    ] {
        assert_eq!(map.frame_at(tick, 48000), Ok(frame));
        assert_eq!(map.tick_at(frame, 48000), Ok(tick));
    }
    for tick in 0..6000 {
        assert_eq!(
            map.tick_at(map.frame_at(tick, 44100).unwrap(), 44100),
            Ok(tick)
        );
    }
    assert!(map.tick_at(1, 0).is_err());
    assert!(map.frame_at(1, 0).is_err());
    assert_eq!(map.frame_at(u64::MAX, u32::MAX), Err(Error::Limit));
    roll.apply(&[Edit::RemoveTempo { tick: 1920 }]).unwrap();
    assert_eq!(roll.tempo_map().frame_at(3840, 48000), Ok(48000));
    check_reopen(&roll);

    let bytes = single(&[
        0, 255, 81, 3, 7, 161, 32, 0, 255, 81, 3, 6, 26, 128, 0, 255, 47, 0,
    ]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    assert_eq!(
        roll.tempo_map().points().next().unwrap().micros_per_quarter,
        400000
    );
    roll.apply(&[Edit::SetTempo {
        tick: 0,
        micros_per_quarter: 1,
    }])
    .unwrap();
    assert_eq!(events(&roll)[0].2, [255, 81, 3, 7, 161, 32]);
    assert_eq!(roll.tempo_map().tick_at(u64::MAX, 1), Err(Error::Limit));
    roll.apply(&[Edit::RemoveTempo { tick: 0 }]).unwrap();
    assert_eq!(
        roll.tempo_map().points().collect::<Vec<_>>(),
        [Tempo {
            tick: 0,
            micros_per_quarter: 500000
        }]
    );
    assert_eq!(events(&roll).len(), 1);
    assert!(roll.undo() && roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn swing_strength_threshold_and_independent_ends() {
    assert_eq!(GRID.snap(239), Ok(0));
    assert_eq!(GRID.snap(240), Ok(600));
    assert_eq!(GRID.snap(720), Ok(960));
    assert_eq!(Grid { swing: -75, ..GRID }.snap(428), Ok(600));
    let half = Grid {
        strength: 50,
        threshold: 172,
        ..GRID
    };
    assert_eq!(half.snap(428), Ok(514));
    assert_eq!(half.snap(429), Ok(429));
    let bytes = demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let id = *roll.notes().keys().next().unwrap();
    let quantize = |start, end| Edit::Quantize {
        ids: vec![id, id],
        start,
        end,
    };
    roll.apply(&[quantize(Some(half), None)]).unwrap();
    assert_eq!(
        (roll.notes()[&id].start, roll.notes()[&id].length),
        (514, 480)
    );
    roll.apply(&[quantize(None, Some(GRID))]).unwrap();
    assert_eq!(
        (roll.notes()[&id].start, roll.notes()[&id].length),
        (514, 446)
    );
    roll.apply(&[
        Edit::Set(
            id,
            RollNote {
                length: 1,
                ..roll.notes()[&id]
            },
        ),
        quantize(Some(GRID), Some(GRID)),
    ])
    .unwrap();
    assert_eq!(
        (roll.notes()[&id].start, roll.notes()[&id].length),
        (600, 480)
    );
    check_reopen(&roll);
}

#[test]
fn fifo_orphans_and_ambiguous_edits() {
    let bytes = single(&[
        0, 0x80, 61, 65, 0, 0x90, 60, 55, 10, 60, 99, 10, 0x80, 60, 1, 10, 0x90, 60, 0, 0, 63, 100,
        0, 0xff, 0x2f, 0,
    ]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let mut notes = roll.notes().iter();
    let (&id, &a) = notes.next().unwrap();
    let (_, b) = notes.next().unwrap();
    assert_eq!((a.start, a.length, a.release), (0, 20, 1));
    assert_eq!((b.start, b.length, b.release), (10, 20, 0));
    assert_eq!(
        roll.apply(&[Edit::Set(id, RollNote { length: 31, ..a })]),
        Err(Error::AmbiguousPairing)
    );
    assert_eq!(
        roll.apply(&[Edit::Insert(RollNote {
            key: 63,
            channel: 0,
            ..note()
        })]),
        Err(Error::AmbiguousPairing)
    );
    assert!(!roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
    roll.apply(&[Edit::Set(id, RollNote { channel: 1, ..a })])
        .unwrap();
    let out = events(&roll);
    assert!(out.contains(&(0, 0, vec![0x80, 61, 65])));
    assert!(out.contains(&(0, 30, vec![0x90, 60, 0])));
    assert!(out.contains(&(0, 30, vec![0x90, 63, 100])));
    check_reopen(&roll);
}

#[test]
fn extensions_unknown_meta_sysex_running_status_and_order() {
    let mut data = vec![
        0, 0xd1, 42, 0, 33, 0, 0xc3, 5, 0, 4, 0, 0x90, 60, 127, 0, 61, 88, 0, 0xb0, 1, 2, 0, 0xe0,
        0, 64, 0, 0xa0, 60, 60, 1, 0xff, 0x70, 0x81, 0,
    ];
    data.extend([0xab; 128]);
    data.extend([
        0, 0xf0, 4, 0x7d, 2, 1, 0xf7, 0, 0xf7, 2, 0xf8, 0xfe, 0, 0xff, 0x7f, 4, 0x99, 1, 2, 3, 10,
        0x90, 60, 0, 0, 61, 0, 0, 0xff, 0x2f, 0,
    ]);
    let mut bytes = single(&data);
    bytes[7] = 8;
    bytes.splice(14..14, *b"XYTEST\0\0\0\x04\xff\0ab");
    bytes.extend(b"LAST\0\0\0\x01!");
    let mut roll = PianoRoll::read(&bytes).unwrap();
    assert_eq!(roll.smf().unwrap(), bytes);
    let (&id, &n) = roll.notes().iter().next().unwrap();
    let before = events(&roll);
    roll.apply(&[Edit::Set(
        id,
        RollNote {
            velocity: 42,
            channel: 5,
            ..n
        },
    )])
    .unwrap();
    let result = roll.smf().unwrap();
    assert_eq!(&result[..28], &bytes[..28]);
    assert!(result.ends_with(b"LAST\0\0\0\x01!"));
    let after = events(&roll);
    assert_eq!(before.len(), after.len());
    assert_eq!(after[4].2, [0x95, 60, 42]);
    assert_eq!(after[13].2, [0x95, 60, 0]);
    for i in 0..before.len() {
        if i != 4 && i != 13 {
            assert_eq!(before[i], after[i]);
        }
    }
    check_reopen(&roll);
}

#[test]
fn evoral_ids_follow_notes_not_absolute_ticks() {
    let bytes = single(&[
        0, 255, 127, 4, 153, 1, 129, 1, 10, 144, 60, 99, 5, 176, 7, 100, 0, 255, 127, 3, 153, 1, 9,
        10, 128, 60, 32, 0, 255, 47, 0,
    ]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    assert_eq!(roll.smf().unwrap(), bytes);
    let (&id, &n) = roll.notes().iter().next().unwrap();
    roll.apply(&[Edit::Set(id, RollNote { start: 20, ..n })])
        .unwrap();
    assert_eq!(
        events(&roll),
        vec![
            (0, 15, vec![176, 7, 100]),
            (0, 15, vec![255, 127, 4, 153, 1, 129, 1]),
            (0, 20, vec![144, 60, 99]),
            (0, 20, vec![255, 127, 3, 153, 1, 9]),
            (0, 35, vec![128, 60, 32]),
            (0, 35, vec![255, 47, 0]),
        ]
    );
    check_reopen(&roll);
    roll.apply(&[Edit::Delete(id)]).unwrap();
    assert_eq!(
        events(&roll),
        vec![(0, 15, vec![176, 7, 100]), (0, 25, vec![255, 47, 0])]
    );
    assert!(roll.undo() && roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn malformed_smf_and_truncations() {
    let bytes = demo();
    for i in 0..bytes.len() {
        assert!(PianoRoll::read(&bytes[..i]).is_err());
    }
    for (offset, value) in [(9, 2), (9, 0), (11, 4), (12, 128), (18, 255)] {
        let mut bad = bytes.clone();
        bad[offset] = value;
        assert!(PianoRoll::read(&bad).is_err());
    }
    let mut bad = bytes;
    bad[12] = 0;
    assert_eq!(PianoRoll::read(&bad).unwrap().ppqn(), 128);
    bad[13] = 0;
    assert!(PianoRoll::read(&bad).is_err());
    for track in [
        &[0, 60, 0][..],
        &[0, 0xf8],
        &[0, 255, 47, 0, 0],
        &[0, 255, 47, 1, 0],
        &[0, 255, 81, 3, 0, 0, 0],
        &[0, 255, 81, 2, 1, 2],
        &[0, 0xf0, 127],
        &[0, 0x90, 128, 1],
        &[0, 0x90, 60, 1, 0, 255, 1, 0, 0, 60, 0],
        &[128, 128, 128, 128, 0],
    ] {
        let mut invalid = track.to_vec();
        invalid.extend([0, 255, 47, 0]);
        assert!(PianoRoll::read(&single(&invalid)).is_err(), "{track:?}");
    }
    assert!(PianoRoll::read(&single(&[0, 144, 60, 1])).is_err());
}

#[test]
fn validate_before_commit_and_reject_delta_overflow() {
    let bytes = single(&[0, 255, 47, 0]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    for n in [
        RollNote {
            channel: 16,
            ..note()
        },
        RollNote {
            velocity: 0,
            ..note()
        },
        RollNote { key: 128, ..note() },
        RollNote {
            release: 128,
            ..note()
        },
        RollNote {
            length: 0,
            ..note()
        },
        RollNote {
            start: u64::MAX,
            ..note()
        },
        RollNote { track: 1, ..note() },
        RollNote {
            start: 0x1000_0000,
            ..note()
        },
    ] {
        assert!(roll.apply(&[Edit::Insert(n)]).is_err());
    }
    for grid in [
        Grid { step: 0, ..GRID },
        Grid { swing: 251, ..GRID },
        Grid {
            strength: 101,
            ..GRID
        },
    ] {
        assert!(
            roll.apply(&[Edit::Quantize {
                ids: vec![],
                start: Some(grid),
                end: None
            }])
            .is_err()
        );
    }
    for value in [0, 0x100_0000] {
        assert!(
            roll.apply(&[Edit::SetTempo {
                tick: 0,
                micros_per_quarter: value
            }])
            .is_err()
        );
    }
    assert!(!roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
    let limit = 0x0fff_ffff;
    let id = roll
        .apply(&[
            Edit::Insert(RollNote {
                start: limit,
                length: limit,
                ..note()
            }),
            Edit::SetTempo {
                tick: 3 * limit,
                micros_per_quarter: 1,
            },
        ])
        .unwrap()[0];
    check_reopen(&roll);
    assert_eq!(roll.apply(&[Edit::Delete(id)]), Err(Error::Limit));
    assert!(roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn select_sustained_chord_and_draw_velocity_ramp() {
    let bytes = demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    assert!(roll.select(1, 0..428, 0..=127, None).is_empty());
    assert!(roll.select(1, 908..910, 0..=127, None).is_empty());
    assert!(roll.select(1, 500..500, 0..=127, None).is_empty());
    assert!(roll.select(1, 480..960, 0..=127, Some(0)).is_empty());
    let ids = roll.select(1, 480..960, 60..=67, Some(1));
    assert_eq!(ids.len(), 3);
    let before = roll.notes().clone();
    let edits: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            let n = before[&id];
            Edit::Set(
                id,
                RollNote {
                    key: n.key + 12,
                    velocity: 64 + 20 * i as u8,
                    ..n
                },
            )
        })
        .collect();
    roll.apply(&edits).unwrap();
    for (&id, n) in roll.notes() {
        if let Some(i) = ids.iter().position(|x| *x == id) {
            assert_eq!(n.velocity, 64 + 20 * i as u8);
            assert_eq!(n.key, before[&id].key + 12);
        } else {
            assert_eq!(*n, before[&id]);
        }
    }
    check_reopen(&roll);
    assert!(roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn mutated_inputs_are_rejected_or_lossless() {
    let mut bytes = demo();
    for i in 0..bytes.len() {
        let original = bytes[i];
        for value in [0, 0x7f, 0x80, 0xff] {
            bytes[i] = value;
            if let Ok(roll) = PianoRoll::read(&bytes) {
                assert_eq!(roll.smf().unwrap(), bytes);
            }
        }
        bytes[i] = original;
    }
}
