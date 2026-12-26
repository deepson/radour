// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(unix)]
use daw_control::cue_map::{Change, Cue, CueMap, Document, Error, Exchange, Field, Stamp};
use daw_control::local_collab::{Link, Pair};
use daw_control::project_transport::Peer;
use serde_json::{Value, json};
use std::io::Write;

const A: Peer = Peer(11);
const B: Peer = Peer(22);

fn base() -> Document {
    Document {
        project: 77,
        id: 8,
        rate: 48000,
        end: 100000,
        cues: vec![
            Cue {
                id: 5,
                actor: "Анна".into(),
                text: "Слушай.".into(),
                start: 5,
                end: 9,
            },
            Cue {
                id: 2,
                actor: "Борис".into(),
                text: "Да.".into(),
                start: 20000,
                end: 30000,
            },
        ],
    }
}

fn pair(me: Peer) -> Pair {
    Pair {
        me,
        other: if me == A { B } else { A },
        project: 77,
        epoch: 917,
    }
}

fn map(me: Peer) -> CueMap {
    CueMap::new(base(), me, pair(me).other).unwrap()
}

fn exchange(a: &mut CueMap, b: &mut CueMap) -> (usize, usize) {
    let (left, right) = Link::pair().unwrap();
    let cursors = (a.cursor(), b.cursor());
    let counts = std::thread::scope(|scope| {
        let remote = scope.spawn(|| {
            let mut pipe = Exchange::join(right, pair(B)).unwrap();
            let received = pipe.sync(b).unwrap();
            assert_eq!(pipe.other_cursor(), Some(cursors.0));
            received
        });
        let mut pipe = Exchange::join(left, pair(A)).unwrap();
        let received = pipe.sync(a).unwrap();
        assert_eq!(pipe.other_cursor(), Some(cursors.1));
        (received, remote.join().unwrap())
    });
    assert_eq!((a.cursor(), b.cursor()), cursors);
    assert_eq!(a.save().unwrap(), b.save().unwrap());
    counts
}

#[test]
fn independent_changes_and_private_cursors_survive_large_pipe_exchange() {
    let (mut a, mut b) = (map(A), map(B));
    let before = a.save().unwrap();
    a.move_cursor(100).unwrap();
    b.move_cursor(99999).unwrap();
    assert_eq!(before, a.save().unwrap());
    let text = "Слышишь?\n".repeat(9000);
    a.edit(5, Change::Text(text.clone())).unwrap();
    b.edit(5, Change::Actor("Вера".into())).unwrap();
    b.edit(
        5,
        Change::Range {
            start: 500,
            end: 25000,
        },
    )
    .unwrap();
    b.edit(2, Change::Text("Уже иду.".into())).unwrap();
    assert_eq!(exchange(&mut a, &mut b), (3, 1));
    assert_eq!(exchange(&mut a, &mut b), (0, 0));
    let current = a.cue(5).unwrap();
    assert_eq!(
        current,
        Cue {
            id: 5,
            actor: "Вера".into(),
            text,
            start: 500,
            end: 25000
        }
    );
    assert_eq!(a.cue(2).unwrap().text, "Уже иду.");
    assert_eq!(a.history().len(), 4);
    let restored = CueMap::restore(&b.save().unwrap(), B).unwrap();
    assert_eq!(restored.cursor(), 0);
    assert_eq!(restored.cue(5).unwrap(), current);
    assert_eq!(a.edit(5, Change::Actor("Катя".into())).unwrap().clock, 4);
}

#[test]
fn conflict_resolution_and_compensation_preserve_atomic_intervals() {
    let (mut a, mut b) = (map(A), map(B));
    let left = a
        .edit(
            5,
            Change::Range {
                start: 8000,
                end: 9000,
            },
        )
        .unwrap();
    let right = b
        .edit(
            5,
            Change::Range {
                start: 100,
                end: 500,
            },
        )
        .unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(
        a.variants(5, Field::Range)
            .iter()
            .map(|op| op.stamp)
            .collect::<Vec<_>>(),
        [right, left]
    );
    let c = a.cue(5).unwrap();
    assert_eq!((c.start, c.end), (100, 500));
    assert!(matches!(a.undo(left), Err(Error::Stale)));
    assert!(matches!(a.undo(right), Err(Error::WrongWriter)));
    let resolution = a
        .edit(
            5,
            Change::Range {
                start: 5000,
                end: 6000,
            },
        )
        .unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(b.variants(5, Field::Range).len(), 1);
    a.undo(resolution).unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(b.variants(5, Field::Range).len(), 2);
    b.undo(right).unwrap();
    exchange(&mut a, &mut b);
    let c = a.cue(5).unwrap();
    assert_eq!((c.start, c.end), (8000, 9000));
    a.undo(left).unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(b.cue(5).unwrap(), base().cues[0]);
}

#[test]
fn concurrent_undo_cannot_mask_an_unseen_replacement() {
    for local in [A, B] {
        let (mut a, mut b) = (map(A), map(B));
        let original = if local == A { &mut a } else { &mut b };
        let old = original.edit(5, Change::Text("Моя правка".into())).unwrap();
        exchange(&mut a, &mut b);
        let (mine, other) = if local == A {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        other
            .edit(5, Change::Text("Изменено коллегой".into()))
            .unwrap();
        mine.undo(old).unwrap();
        exchange(&mut a, &mut b);
        for m in [a, b] {
            let r = CueMap::restore(&m.save().unwrap(), local).unwrap();
            assert_eq!(r.cue(5).unwrap().text, "Изменено коллегой");
            assert_eq!(r.variants(5, Field::Text).len(), 1);
        }
    }
}

#[test]
fn replay_after_restart_preserves_both_offline_branches() {
    let (mut a, mut b) = (map(A), map(B));
    a.edit(5, Change::Text("Один".into())).unwrap();
    exchange(&mut a, &mut b);
    a.edit(5, Change::Text("Слева".into())).unwrap();
    b.edit(5, Change::Text("Справа".into())).unwrap();
    let mut a = CueMap::restore(&a.save().unwrap(), A).unwrap();
    let mut b = CueMap::restore(&b.save().unwrap(), B).unwrap();
    assert_eq!(exchange(&mut a, &mut b), (1, 1));
    assert_eq!(a.variants(5, Field::Text).len(), 2);
    assert_eq!(a.cue(5).unwrap().text, "Справа");
    let merged = a.edit(5, Change::Text("Слева и справа".into())).unwrap();
    assert_eq!(merged.clock, 3);
    exchange(&mut a, &mut b);
    assert_eq!(b.variants(5, Field::Text).len(), 1);
    assert_eq!(b.cue(5).unwrap().text, "Слева и справа");
}

#[test]
fn malformed_input_does_not_consume_a_stamp_or_move_the_cursor() {
    let mut a = map(A);
    let before = a.save().unwrap();
    for change in [
        Change::Text("   ".into()),
        Change::Text("x".repeat(256 * 1024 + 1)),
        Change::Actor("y".repeat(4097)),
        Change::Text("ноль\0".into()),
        Change::Actor("\n".into()),
        Change::Range { start: 0, end: 0 },
        Change::Range { start: 5, end: 4 },
        Change::Range {
            start: 5,
            end: 100001,
        },
    ] {
        assert!(matches!(a.edit(5, change), Err(Error::InvalidValue)));
    }
    assert!(matches!(
        a.edit(99, Change::Actor("Я".into())),
        Err(Error::UnknownCue)
    ));
    assert!(matches!(a.move_cursor(100001), Err(Error::InvalidValue)));
    assert_eq!(a.cursor(), 0);
    assert_eq!(before, a.save().unwrap());
    assert_eq!(
        a.edit(5, Change::Text("А".into())).unwrap(),
        Stamp {
            clock: 1,
            author: A.0
        }
    );
    let mut dup = base();
    dup.cues[1].id = 5;
    assert!(matches!(CueMap::new(dup, A, B), Err(Error::Collision)));
    assert!(matches!(CueMap::new(base(), A, A), Err(Error::WrongWriter)));
}

#[test]
fn replay_rejects_reused_stamps_truncation_and_invalid_undo_targets() {
    let mut a = map(A);
    a.edit(5, Change::Text("Первый".into())).unwrap();
    let second = a.edit(5, Change::Text("Второй".into())).unwrap();
    a.undo(second).unwrap();
    let data = a.save().unwrap();
    assert!(matches!(
        CueMap::restore(&data[..data.len() - 1], A),
        Err(Error::Protocol)
    ));
    assert!(matches!(
        CueMap::restore(&data, Peer(99)),
        Err(Error::WrongWriter)
    ));
    let raw: Value = serde_json::from_slice(&data).unwrap();
    let check = |v: &Value| CueMap::restore(&serde_json::to_vec(v).unwrap(), A);
    let mut stale = raw.clone();
    stale["edits"][2]["operation"]["Undo"]["clock"] = json!(1);
    assert!(matches!(check(&stale), Err(Error::BrokenHistory)));
    let mut missing = raw.clone();
    missing["edits"].as_array_mut().unwrap().remove(0);
    assert!(matches!(check(&missing), Err(Error::BrokenHistory)));
    let mut replay = raw.clone();
    replay["edits"]
        .as_array_mut()
        .unwrap()
        .push(raw["edits"][0].clone());
    assert_eq!(check(&replay).unwrap().history().len(), 3);
    replay["edits"][3]["cue"] = json!(2);
    assert!(matches!(check(&replay), Err(Error::Collision)));
}

#[test]
fn preview_freezes_half_open_range_and_never_uses_monitor_audio() {
    let mut a = map(A);
    let pcm: Vec<_> = (0..23).map(|i| i as f32 * -0.5).collect();
    a.edit(5, Change::Range { start: 0, end: 13 }).unwrap();
    let mut preview = a.preview(5, 48000, &pcm).unwrap();
    a.edit(5, Change::Range { start: 15, end: 20 }).unwrap();
    let mut out = [1.0; 8];
    assert_eq!(preview.render(&mut out), 8);
    assert_eq!(out[0].to_bits(), (-0.0f32).to_bits());
    assert_eq!(&out, &pcm[..8]);
    assert_eq!(preview.render(&mut out), 5);
    assert_eq!(out[..5], pcm[8..13]);
    assert_eq!(out[5..], [0.; 3]);
    assert_eq!(preview.render(&mut out), 0);
    assert_eq!(out, [0.; 8]);
    assert!(matches!(
        a.preview(5, 44100, &pcm),
        Err(Error::WrongDocument)
    ));
    assert!(matches!(
        a.preview(5, 48000, &pcm[..19]),
        Err(Error::InvalidValue)
    ));
}

// Script the smaller peer on the other end of the actual anonymous pipes.
fn inject(payload: &[u8], declared: u32) -> (Exchange, Link) {
    let (here, mut there) = Link::pair().unwrap();
    let mut hello = b"DLCE\x01".to_vec();
    for field in [77u128, 917, A.0, B.0] {
        hello.extend(field.to_le_bytes());
    }
    there.outbound.write_all(&hello).unwrap();
    let pipe = Exchange::join(here, pair(B)).unwrap();
    there.outbound.write_all(&55u64.to_le_bytes()).unwrap();
    there.outbound.write_all(&declared.to_le_bytes()).unwrap();
    there.outbound.write_all(payload).unwrap();
    (pipe, there)
}

#[test]
fn broken_pipe_and_bad_documents_leave_no_partial_edits() {
    let mut b = map(B);
    b.move_cursor(87).unwrap();
    b.edit(2, Change::Actor("Вика".into())).unwrap();
    let before = b.save().unwrap();
    let mut a = map(A);
    a.edit(5, Change::Text("Успеет ли примениться?".into()))
        .unwrap();
    a.edit(5, Change::Actor("Женя".into())).unwrap();
    let body: Value = serde_json::from_slice(&a.save().unwrap()).unwrap();
    for case in 0..6 {
        let mut archive = body.clone();
        match case {
            0 => archive["base"]["id"] = json!(9),
            1 => archive["base"]["cues"][0]["text"] = json!("Другая основа"),
            2 => archive["edits"][1]["cue"] = json!(1000),
            3 => archive["edits"][1]["stamp"]["author"] = json!(22),
            _ => {}
        }
        let bytes = serde_json::to_vec(&archive).unwrap();
        let size = match case {
            4 => u32::MAX,
            5 => bytes.len() as u32 + 1,
            _ => bytes.len() as u32,
        };
        let (mut pipe, peer) = inject(&bytes, size);
        drop(peer.outbound);
        assert!(pipe.sync(&mut b).is_err());
        assert_eq!(pipe.other_cursor(), None);
        assert!(matches!(pipe.sync(&mut b), Err(Error::Closed)));
        assert_eq!(b.save().unwrap(), before);
        assert_eq!(b.cursor(), 87);
    }
    assert_eq!(exchange(&mut a, &mut b), (1, 2));
    assert_eq!(b.cue(5).unwrap().actor, "Женя");
}

#[test]
fn full_width_identifiers_round_trip_without_float_conversion() {
    let mut doc = base();
    doc.project = u128::MAX - 3;
    doc.id = u128::MAX - 1;
    let me = Peer(u128::MAX);
    let mut a = CueMap::new(doc, me, Peer(0)).unwrap();
    let key = a.edit(5, Change::Actor("Оля".into())).unwrap();
    a.undo(key).unwrap();
    let saved = a.save().unwrap();
    assert_eq!(CueMap::restore(&saved, me).unwrap().save().unwrap(), saved);
}

#[test]
fn a_peer_must_send_a_self_contained_history_even_when_we_know_the_parent() {
    let (mut a, mut b) = (map(A), map(B));
    a.edit(5, Change::Text("Уже здесь".into())).unwrap();
    exchange(&mut a, &mut b);
    a.edit(5, Change::Text("Без предка".into())).unwrap();
    let mut broken: Value = serde_json::from_slice(&a.save().unwrap()).unwrap();
    broken["edits"].as_array_mut().unwrap().remove(0);
    let bytes = serde_json::to_vec(&broken).unwrap();
    let before = b.save().unwrap();
    let (mut pipe, _peer) = inject(&bytes, bytes.len() as u32);
    assert!(matches!(pipe.sync(&mut b), Err(Error::BrokenHistory)));
    assert_eq!(b.save().unwrap(), before);
    assert_eq!(exchange(&mut a, &mut b), (0, 1));
}

#[test]
fn editor_reads_the_complete_sheet_in_timeline_order_after_replay() {
    let (mut a, mut b) = (map(A), map(B));
    a.edit(
        5,
        Change::Range {
            start: 31000,
            end: 42000,
        },
    )
    .unwrap();
    b.edit(2, Change::Actor("Диктор".into())).unwrap();
    exchange(&mut a, &mut b);
    let doc = CueMap::restore(&b.save().unwrap(), B).unwrap().document();
    assert_eq!(doc, a.document());
    assert_eq!(doc.cues, [a.cue(2).unwrap(), a.cue(5).unwrap()]);
    assert_eq!(doc.cues[0].actor, "Диктор");
    assert_eq!(doc.cues[1].start, 31000);
}

#[test]
fn wrong_epoch_cannot_publish_presence_or_history() {
    let (local, mut peer) = Link::pair().unwrap();
    let mut hello = b"DLCE\x01".to_vec();
    for field in [77u128, 916, B.0, A.0] {
        hello.extend(field.to_le_bytes());
    }
    peer.outbound.write_all(&hello).unwrap();
    assert!(matches!(
        Exchange::join(local, pair(A)),
        Err(Error::Protocol)
    ));
}
