#[path = "../examples/midi_roll/pedal.rs"]
mod pedal;
use daw_lab_core::midi::{Edit, Error, Lane, PianoRoll, Velocity};
use pedal::pedal_demo;
use std::ops::Range;

const KEYS: Lane = Lane {
    track: 0,
    channel: 2,
};

fn paint(ticks: Range<u64>, value: u8) -> Edit {
    Edit::Sustain {
        lane: KEYS,
        ticks,
        value,
    }
}

fn points(roll: &PianoRoll<'_>) -> Vec<(u64, u8)> {
    roll.pedal_events(KEYS).unwrap().collect()
}

fn events(roll: &PianoRoll<'_>) -> Vec<(usize, u64, Vec<u8>)> {
    let mut list = vec![];
    roll.visit_events(|t, p, msg| list.push((t, p, msg.to_vec())));
    list
}

fn verify(roll: &PianoRoll<'_>) {
    let bytes = roll.smf().unwrap();
    let reopened = PianoRoll::read(&bytes).unwrap();
    assert_eq!(events(roll), events(&reopened));
    assert_eq!(reopened.smf().unwrap(), bytes);
}

fn single(data: &[u8]) -> Vec<u8> {
    let mut src = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    src.extend((data.len() as u32).to_be_bytes());
    src.extend(data);
    src
}

#[test]
fn one_group_overlapping_keys_exact_before_after_and_undo() {
    let bytes = pedal_demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let before = events(&roll);
    assert_eq!(roll.smf().unwrap(), bytes);
    assert_eq!(points(&roll), [(0, 23), (20, 0), (50, 63), (50, 7)]);
    let ids = roll.select(0, 0..80, 0..=127, Some(2));
    assert_eq!(ids.len(), 4);
    let ends = |roll: &PianoRoll<'_>| {
        ids.iter()
            .map(|&id| roll.sustained_end(id).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(ends(&roll), [20, 30, 30, 60]);
    let other = roll.select(1, 0..80, 0..=127, Some(2))[0];
    assert_eq!(roll.sustained_end(other), Ok(100));
    let mut selection = ids.clone();
    selection.reverse();
    selection.push(ids[1]);
    let group = [
        Edit::Velocity {
            ids: selection,
            attack: Some(Velocity::Ramp { from: 40, to: 120 }),
            release: None,
        },
        paint(0..80, 127),
    ];
    roll.apply(&group).unwrap();
    assert_eq!(points(&roll), [(0, 127), (80, 7)]);
    assert_eq!(ends(&roll), [80; 4]);
    assert_eq!(roll.sustained_end(other), Ok(100));
    assert_eq!(
        roll.pedal_at(
            Lane {
                track: 0,
                channel: 3
            },
            30
        ),
        Ok(99)
    );
    assert_eq!(roll.pedal_at(KEYS, 79), Ok(127));
    assert_eq!(roll.pedal_at(KEYS, 80), Ok(7));

    // Independent event-by-event expectation. Keep all other controllers,
    // the same-tick order, SysEx, unknown meta, release bytes and both EOTs.
    let mut expected = before;
    expected.retain(|(track, _, msg)| *track != 0 || !msg.starts_with(&[0xb2, 64]));
    for (track, t, msg) in &mut expected {
        if *track == 0 && msg[0] == 0x92 && msg[2] != 0 {
            msg[2] = match *t {
                0 => 40,
                10 => 60,
                40 => 120,
                _ => panic!(),
            };
        }
    }
    expected.insert(1, (0, 0, vec![0xb2, 64, 127]));
    let i = expected
        .iter()
        .position(|(track, t, _)| *track == 0 && *t == 80)
        .unwrap();
    expected.insert(i, (0, 80, vec![0xb2, 64, 7]));
    assert_eq!(events(&roll), expected);
    verify(&roll);
    let after = roll.smf().unwrap();
    roll.apply(&group).unwrap(); // idempotent
    assert!(roll.undo());
    assert!(!roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
    assert!(roll.redo());
    assert_eq!(roll.smf().unwrap(), after);
}

#[test]
fn offsets_release_velocity_chords_and_clamps() {
    let bytes = pedal_demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let ids = roll.select(0, 0..80, 0..=127, Some(2));
    let pair = vec![ids[1], ids[2], ids[1]];
    roll.apply(&[Edit::Velocity {
        ids: pair.clone(),
        attack: Some(Velocity::Offset(1)),
        release: Some(Velocity::Set(34)),
    }])
    .unwrap();
    assert_eq!(roll.notes()[&ids[1]].velocity, 66);
    assert_eq!(roll.notes()[&ids[2]].velocity, 76);
    assert!(events(&roll).contains(&(0, 30, vec![0x82, 60, 34])));
    roll.apply(&[Edit::Velocity {
        ids: pair,
        attack: Some(Velocity::Ramp { from: 45, to: 99 }),
        release: Some(Velocity::Offset(i16::MIN)),
    }])
    .unwrap();
    assert!(events(&roll).contains(&(0, 30, vec![0x92, 60, 0])));
    assert_eq!(roll.notes()[&ids[2]].velocity, 45);
    roll.apply(&[Edit::Velocity {
        ids: ids.clone(),
        attack: Some(Velocity::Offset(i16::MIN)),
        release: Some(Velocity::Offset(i16::MAX)),
    }])
    .unwrap();
    for id in ids {
        assert_eq!(
            (roll.notes()[&id].velocity, roll.notes()[&id].release),
            (1, 127)
        );
    }
    verify(&roll);
    assert!(roll.undo() && roll.undo() && roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn boundary_restores_before_release_but_keeps_later_cc_at_same_tick() {
    let bytes = single(&[
        0, 0xb2, 64, 91, 0, 0x92, 60, 70, 20, 0x82, 60, 30, 0, 0xb2, 64, 109, 20, 64, 0, 0, 255,
        47, 0,
    ]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let id = *roll.notes().keys().next().unwrap();
    roll.apply(&[paint(10..20, 0)]).unwrap();
    assert_eq!(
        points(&roll),
        [(0, 91), (10, 0), (20, 91), (20, 109), (40, 0)]
    );
    assert_eq!(roll.sustained_end(id), Ok(40));
    let at20: Vec<_> = events(&roll)
        .into_iter()
        .filter(|e| e.1 == 20)
        .map(|e| e.2)
        .collect();
    assert_eq!(
        at20,
        [vec![178, 64, 91], vec![130, 60, 30], vec![178, 64, 109]]
    );
    roll.apply(&[paint(20..40, 63)]).unwrap();
    assert_eq!(roll.sustained_end(id), Ok(20));
    assert_eq!(points(&roll), [(0, 91), (10, 0), (20, 63), (40, 0)]);
    assert!(roll.undo() && roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn simultaneous_pedal_before_and_after_note_off() {
    let bytes = single(&[
        0, 0x92, 60, 70, 0, 62, 70, 10, 0x82, 60, 30, 0, 0xb2, 64, 64, 0, 0x82, 62, 31, 20, 0xb2,
        64, 63, 0, 0xff, 47, 0,
    ]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let ids = roll.select(0, 0..10, 60..=62, Some(2));
    assert_eq!(roll.sustained_end(ids[0]), Ok(10));
    assert_eq!(roll.sustained_end(ids[1]), Ok(30));
    roll.apply(&[paint(10..30, 100)]).unwrap();
    assert_eq!(roll.sustained_end(ids[0]), Ok(30));
    assert_eq!(roll.sustained_end(ids[1]), Ok(30));
    assert_eq!(points(&roll), [(10, 100), (30, 63)]);
    verify(&roll);
}

#[test]
fn reset_controllers_is_preserved_and_pedal_reasserted_in_order() {
    let bytes = single(&[
        0, 0xb2, 64, 100, 10, 121, 42, 0, 1, 55, 0, 0x92, 63, 80, 5, 63, 0, 5, 0xb2, 121, 0, 10,
        255, 47, 0,
    ]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    assert_eq!(roll.pedal_at(KEYS, 10), Ok(0));
    let id = *roll.notes().keys().next().unwrap();
    roll.apply(&[paint(10..25, 75)]).unwrap();
    assert_eq!(points(&roll), [(0, 100), (10, 75), (20, 75), (25, 0)]);
    assert_eq!(roll.sustained_end(id), Ok(20));
    assert_eq!(
        &events(&roll)[1..4],
        &[
            (0, 10, vec![178, 121, 42]),
            (0, 10, vec![178, 64, 75]),
            (0, 10, vec![178, 1, 55])
        ]
    );
    verify(&roll);
    roll.apply(&[paint(10..25, 75)]).unwrap();
    assert!(roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn end_of_track_hanging_pedal_and_exported_tail() {
    let bytes = single(&[0, 0x92, 60, 1, 10, 60, 0, 20, 255, 47, 0]);
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let id = *roll.notes().keys().next().unwrap();
    for end in [30, 200] {
        roll.apply(&[paint(10..end, 64)]).unwrap();
        assert_eq!(roll.sustained_end(id), Ok(end));
        let out = events(&roll);
        assert_eq!(
            &out[out.len() - 2..],
            &[(0, end, vec![178, 64, 0]), (0, end, vec![255, 47, 0])]
        );
        verify(&roll);
        assert!(roll.undo());
    }
    let bytes = single(&[0, 0xb2, 64, 65, 0, 0x92, 60, 1, 10, 60, 0, 20, 255, 47, 0]);
    let roll = PianoRoll::read(&bytes).unwrap();
    let id = *roll.notes().keys().next().unwrap();
    assert_eq!(roll.sustained_end(id), Ok(30));
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn invalid_group_and_delta_limit_leave_redo_intact() {
    let bytes = pedal_demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let id = *roll.notes().keys().next().unwrap();
    roll.apply(&[paint(10..20, 127)]).unwrap();
    assert!(roll.undo());
    for bad in [
        paint(11..11, 20),
        paint(0..40, 128),
        paint(0..u64::MAX, 88),
        Edit::Sustain {
            lane: Lane {
                track: 2,
                channel: 0,
            },
            ticks: 0..1,
            value: 1,
        },
        Edit::Sustain {
            lane: Lane {
                track: 0,
                channel: 16,
            },
            ticks: 0..1,
            value: 1,
        },
        Edit::Velocity {
            ids: vec![id],
            attack: Some(Velocity::Set(0)),
            release: None,
        },
        Edit::Velocity {
            ids: vec![],
            attack: None,
            release: Some(Velocity::Ramp { from: 128, to: 0 }),
        },
        Edit::Velocity {
            ids: vec![id],
            attack: None,
            release: None,
        },
    ] {
        assert!(roll.apply(&[paint(20..50, 45), bad]).is_err());
        assert_eq!(roll.smf().unwrap(), bytes);
    }
    assert_eq!(
        roll.apply(&[
            Edit::Delete(id),
            Edit::Velocity {
                ids: vec![id],
                attack: Some(Velocity::Set(1)),
                release: None
            }
        ]),
        Err(Error::MissingNote)
    );
    assert!(!roll.undo());
    assert!(roll.redo());
}

#[test]
fn all_channels_and_adjacent_ranges_follow_an_independent_tick_table() {
    let bytes = pedal_demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    let mut table = [[0u8; 121]; 16];
    table[2][..20].fill(23);
    table[2][50..].fill(7);
    table[3][..80].fill(99);
    for i in 0..96 {
        let c = i % 16;
        let lane = Lane {
            track: 0,
            channel: c as u8,
        };
        let start = (i * 17) % 90;
        let end = start + 1 + (i * 7) % 30;
        let value = ((i * 43) % 128) as u8;
        roll.apply(&[Edit::Sustain {
            lane,
            ticks: start as u64..end as u64,
            value,
        }])
        .unwrap();
        table[c][start..end].fill(value);
        for (tick, &v) in table[c].iter().enumerate() {
            assert_eq!(roll.pedal_at(lane, tick as u64), Ok(v));
        }
    }
    verify(&roll);
    while roll.undo() {}
    assert_eq!(roll.smf().unwrap(), bytes);
}

#[test]
fn same_value_no_op_and_adjacent_intervals_restore_at_original_boundary() {
    let bytes = pedal_demo();
    let mut roll = PianoRoll::read(&bytes).unwrap();
    roll.apply(&[paint(0..10, 23)]).unwrap();
    assert!(!roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
    roll.apply(&[paint(5..10, 66), paint(10..50, 97)]).unwrap();
    assert_eq!(
        points(&roll),
        [(0, 23), (5, 66), (10, 97), (50, 63), (50, 7)]
    );
    assert_eq!(roll.pedal_at(KEYS, 50), Ok(7));
    verify(&roll);
    assert!(roll.undo());
    assert_eq!(roll.smf().unwrap(), bytes);
}
