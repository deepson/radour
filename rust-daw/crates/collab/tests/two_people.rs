// SPDX-License-Identifier: GPL-3.0-or-later
use daw_collab::*;

const ALICE: ActorId = ActorId(10);
const BOB: ActorId = ActorId(20);

fn project() -> Project {
    Project {
        id: ProjectId(777),
        sample_rate: 48_000.try_into().unwrap(),
    }
}

fn label(name: &str) -> Change {
    Change::Label(name.to_owned())
}

fn original() -> OriginalPcm {
    OriginalPcm {
        blake3: [0xab; 32],
        frames: 96_000.try_into().unwrap(),
        channels: 1.try_into().unwrap(),
        sample_rate: 48_000.try_into().unwrap(),
    }
}

#[test]
fn disconnected_edits_to_different_fields_both_survive() {
    let mut a = Replica::new(project(), ALICE);
    let mut b = Replica::new(project(), BOB);
    let region = a.create(Change::Source(original())).unwrap();
    let id = region.target;
    b.apply(region).unwrap();

    let rename = a.edit(id, label("Припев")).unwrap();
    let gain = b.edit(id, Change::GainDb(-3)).unwrap();
    assert_eq!(b.apply(rename.clone()), Ok(Applied::Current));
    assert_eq!(b.apply(rename.clone()), Ok(Applied::Duplicate));
    a.apply(gain.clone()).unwrap();
    for replica in [&a, &b] {
        assert_eq!(replica.get(id, Field::Label), Some(&rename));
        assert_eq!(replica.get(id, Field::Gain), Some(&gain));
        assert_eq!(replica.history().count(), 3);
    }
    assert!(a.history().eq(b.history()));
}

fn permutations(events: &mut [Edit], at: usize, test: &mut impl FnMut(&[Edit])) {
    if at == events.len() {
        test(events);
        return;
    }
    for i in at..events.len() {
        events.swap(i, at);
        permutations(events, at + 1, test);
        events.swap(i, at);
    }
}

#[test]
fn conflicting_moves_converge_for_all_120_orders_including_edits_before_creation() {
    let mut a = Replica::new(project(), ALICE);
    let mut b = Replica::new(project(), BOB);
    let left = a.create(label("Левый")).unwrap();
    let right = b.create(label("Правый")).unwrap();
    a.apply(right.clone()).unwrap();
    b.apply(left.clone()).unwrap();
    let clip = a.create(Change::Source(original())).unwrap();
    let id = clip.target;
    b.apply(clip.clone()).unwrap();
    let x = a
        .edit(
            id,
            Change::Placement {
                track: left.target,
                start: 17,
            },
        )
        .unwrap();
    let y = b
        .edit(
            id,
            Change::Placement {
                track: right.target,
                start: 42,
            },
        )
        .unwrap();
    assert_eq!(x.stamp.clock, y.stamp.clock);
    assert_eq!(a.apply(y.clone()), Ok(Applied::Current));
    assert_eq!(b.apply(x.clone()), Ok(Applied::Superseded));

    let mut events = [left, right, clip, x, y.clone()];
    let mut checked = 0;
    permutations(&mut events, 0, &mut |order| {
        let mut replay = Replica::new(project(), ALICE);
        for event in order {
            replay.apply(event.clone()).unwrap();
            assert_eq!(replay.apply(event.clone()), Ok(Applied::Duplicate));
        }
        assert!(replay.visible(id));
        assert_eq!(replay.get(id, Field::Placement), Some(&y));
        assert!(replay.history().eq(a.history()));
        assert!(replay.history().eq(b.history()));
        let later = replay.edit(id, label("Соло")).unwrap();
        assert!(later.stamp.clock > y.stamp.clock);
        checked += 1;
    });
    assert_eq!(checked, 120);
}

#[test]
fn removal_is_not_undone_by_rename_or_late_creation() {
    let mut a = Replica::new(project(), ALICE);
    let mut b = Replica::new(project(), BOB);
    let first = a.create(label("Тема")).unwrap();
    let id = first.target;
    let removed = a.edit(id, Change::Removed(true)).unwrap();
    b.apply(removed).unwrap();
    assert!(!b.visible(id));
    b.edit(id, label("Новая тема")).unwrap();
    b.apply(first).unwrap();
    assert!(!b.visible(id));
    b.edit(id, Change::Removed(false)).unwrap();
    assert!(b.visible(id));
}

#[test]
fn errors_cannot_mutate_an_existing_project() {
    let mut a = Replica::new(project(), ALICE);
    let item = a.create(label("Куплет")).unwrap();
    let mut foreign = item.clone();
    foreign.project.id = ProjectId(555);
    assert_eq!(a.apply(foreign), Err(Error::WrongProject));
    let mut wrong_rate = item.clone();
    wrong_rate.project.sample_rate = 44_100.try_into().unwrap();
    assert_eq!(a.apply(wrong_rate), Err(Error::WrongProject));
    let mut conflict = item.clone();
    conflict.change = label("Подмена");
    assert_eq!(a.apply(conflict), Err(Error::ReusedStamp));
    assert_eq!(a.edit(item.target, label(" ")), Err(Error::BadLabel));
    assert_eq!(a.edit(item.target, Change::GainDb(13)), Err(Error::BadGain));
    assert!(a.history().eq([&item]));
}

fn playing(frame: Frame) -> Playback {
    Playback {
        frame,
        playing: true,
    }
}

#[test]
fn independent_cursors_and_opt_in_playback_only() {
    let mut a = Presence::new(project(), ALICE);
    let mut b = Presence::new(project(), BOB);
    let first = a.publish(77, playing(100), None).unwrap();
    let other = b.publish(42, Playback::default(), None).unwrap();
    assert_eq!(b.follow(Some(ALICE)), Err(Error::UnknownPeer));
    let mut foreign = first;
    foreign.project.id = ProjectId(999);
    assert_eq!(b.receive(foreign), Err(Error::WrongProject));
    assert_eq!(b.peer(ALICE), None);
    assert_eq!(b.receive(first), Ok(None));
    assert_eq!(a.receive(other), Ok(None));
    assert_eq!(b.peer(ALICE).unwrap().cursor, 77);
    assert_eq!(a.peer(BOB).unwrap().cursor, 42);
    assert_eq!(b.follow(Some(ALICE)), Ok(Some(playing(100))));
    let cursor_only = a.publish(90, playing(100), None).unwrap();
    assert_eq!(b.receive(cursor_only), Ok(None));
    let update = a.publish(95, playing(120), None).unwrap();
    assert_eq!(b.receive(update), Ok(Some(playing(120))));
    assert_eq!(b.receive(first), Ok(None));
    assert_eq!(b.peer(ALICE), Some(&update));
    assert_eq!(b.follow(None), Ok(None));
    assert_eq!(
        b.receive(a.publish(99, playing(135), None).unwrap()),
        Ok(None)
    );
    b.follow(Some(ALICE)).unwrap();
    b.set_recording(true);
    assert_eq!(b.follow(Some(ALICE)), Err(Error::Recording));
    assert_eq!(
        b.receive(a.publish(99, Playback::default(), None).unwrap()),
        Ok(None)
    );
    b.set_recording(false);
    assert_eq!(
        b.receive(a.publish(99, playing(200), None).unwrap()),
        Ok(None)
    );
}

#[test]
fn mic_needs_an_offer_and_local_choice_and_is_not_a_source_file() {
    let mut a = Presence::new(project(), ALICE);
    let mut b = Presence::new(project(), BOB);
    let mut log = Replica::new(project(), BOB);
    let clip = log.create(Change::Source(original())).unwrap();
    let stream = MonitorStream(7);
    b.receive(a.publish(1, playing(1), None).unwrap()).unwrap();
    assert_eq!(b.select_mic(Some(ALICE)), Err(Error::NoMicOffer));
    let offer = a.publish(1, playing(2), Some(stream)).unwrap();
    b.receive(offer).unwrap();
    assert_eq!(b.mic(), None);
    b.select_mic(Some(ALICE)).unwrap();
    assert_eq!(
        b.mic(),
        Some(MicInput {
            peer: ALICE,
            stream
        })
    );
    let changed = a.publish(1, playing(3), Some(MonitorStream(8))).unwrap();
    b.receive(changed).unwrap();
    assert_eq!(b.mic(), None);
    b.select_mic(Some(ALICE)).unwrap();
    b.follow(Some(ALICE)).unwrap();
    b.disconnect(ALICE);
    assert_eq!(b.mic(), None);
    b.receive(offer).unwrap();
    assert_eq!(b.peer(ALICE), None);
    assert_eq!(
        b.receive(a.publish(2, playing(4), Some(stream)).unwrap()),
        Ok(None)
    );
    assert_eq!(b.mic(), None);
    b.select_mic(Some(ALICE)).unwrap();
    b.select_mic(None).unwrap();
    assert_eq!(b.mic(), None);
    b.select_mic(Some(ALICE)).unwrap();
    b.receive(a.publish(3, playing(5), None).unwrap()).unwrap();
    assert_eq!(b.mic(), None);
    assert_eq!(log.get(clip.target, Field::Source), Some(&clip));
    assert_eq!(log.history().count(), 1);
}
