// SPDX-License-Identifier: GPL-3.0-or-later
use daw_collab::*;

fn writer(id: u128) -> Replica {
    Replica::new(
        Project {
            id: ProjectId(37),
            sample_rate: 48_000.try_into().unwrap(),
        },
        ActorId(id),
    )
}

#[test]
fn rejoin_repairs_holes_in_both_directions_even_below_known_clocks() {
    let (mut a, mut b) = (writer(1), writer(2));
    let take = a.create(Change::Label("Дубль".into())).unwrap();
    let id = take.target;
    b.apply(take.clone()).unwrap();
    let quiet = a.edit(id, Change::GainDb(-9)).unwrap();
    let loud = b.edit(id, Change::GainDb(2)).unwrap();
    let hide = b.edit(id, Change::Removed(true)).unwrap();
    let name = a.edit(id, Change::Label("Вдох".into())).unwrap();
    a.apply(hide.clone()).unwrap();
    b.apply(name.clone()).unwrap();

    assert_eq!(
        a.reconcile(&mut b),
        Ok(Exchange {
            received: 1,
            sent: 1
        })
    );
    for replica in [&a, &b] {
        assert!(!replica.visible(id));
        assert_eq!(replica.get(id, Field::Gain), Some(&loud));
        assert_eq!(replica.get(id, Field::Label), Some(&name));
        assert!(replica.history().eq([&take, &quiet, &loud, &name, &hide]));
    }
    assert_eq!(b.reconcile(&mut a), Ok(Exchange::default()));
    assert_eq!(a.apply(quiet.clone()), Ok(Applied::Duplicate));
    assert_eq!(
        a.replace_if_current(id, quiet.stamp, Change::GainDb(0)),
        Err(Error::StaleField)
    );
    assert_eq!(
        a.replace_if_current(id, loud.stamp, Change::Removed(false)),
        Err(Error::StaleField)
    );
    let restore = a
        .replace_if_current(id, hide.stamp, Change::Removed(false))
        .unwrap();
    assert_eq!(restore.stamp.clock.get(), 4);
    assert_eq!(
        b.reconcile(&mut a),
        Ok(Exchange {
            received: 1,
            sent: 0
        })
    );
    assert!(a.visible(id) && b.visible(id));
    assert!(a.history().eq(b.history()));
    assert_eq!(b.history().count(), 6);
}

#[test]
fn incompatible_logs_fail_before_import_in_either_direction() {
    let (mut a, mut b) = (writer(1), writer(2));
    let local = a.create(Change::GainDb(0)).unwrap();
    let remote = b.create(Change::GainDb(2)).unwrap();
    let edit = a.edit(local.target, Change::GainDb(1)).unwrap();
    let collision = Edit {
        change: Change::GainDb(3),
        ..edit.clone()
    };
    b.apply(collision.clone()).unwrap();
    assert_eq!(a.reconcile(&mut b), Err(Error::ReusedStamp));
    assert!(a.history().eq([&local, &edit]));
    assert!(b.history().eq([&remote, &collision]));
    assert_eq!(a.reconcile(&mut writer(1)), Err(Error::SameWriter));
    let mut other = Replica::new(
        Project {
            sample_rate: 44_100.try_into().unwrap(),
            ..edit.project
        },
        ActorId(3),
    );
    assert_eq!(a.reconcile(&mut other), Err(Error::WrongProject));
    assert_eq!(other.history().count(), 0);
    assert_eq!(a.create(Change::GainDb(1)).unwrap().stamp.clock.get(), 3);
}

/// Independent oracle: each edit is known on the left, right, or both.
/// Compare the merged state against explicit winners and the sorted log.
#[test]
fn every_distribution_of_six_edits_converges_after_one_exchange() {
    let (mut a, mut b) = (writer(1), writer(2));
    let take = a.create(Change::Label("Дубль".into())).unwrap();
    let id = take.target;
    b.apply(take.clone()).unwrap();
    let quiet = a.edit(id, Change::GainDb(-9)).unwrap();
    let loud = b.edit(id, Change::GainDb(2)).unwrap();
    let hide = a.edit(id, Change::Removed(true)).unwrap();
    let name = b.edit(id, Change::Label("Ника".into())).unwrap();
    let show = a.edit(id, Change::Removed(false)).unwrap();
    let sorted = [&take, &quiet, &loud, &hide, &name, &show];

    for mask in 0..3_usize.pow(6) {
        let (mut left, mut right) = (writer(3), writer(4));
        let mut distribution = mask;
        let mut expected = Exchange::default();
        for edit in sorted.into_iter().rev() {
            let at = distribution % 3;
            distribution /= 3;
            if at != 0 {
                left.apply(edit.clone()).unwrap();
                assert_eq!(left.apply(edit.clone()), Ok(Applied::Duplicate));
            } else {
                expected.received += 1;
            }
            if at != 1 {
                right.apply(edit.clone()).unwrap();
            } else {
                expected.sent += 1;
            }
        }
        assert_eq!(left.reconcile(&mut right), Ok(expected), "mask {mask}");
        assert_eq!(right.reconcile(&mut left), Ok(Exchange::default()));
        for r in [&mut left, &mut right] {
            assert!(r.history().eq(sorted), "mask {mask}");
            assert!(r.visible(id));
            assert_eq!(r.get(id, Field::Gain), Some(&loud));
            assert_eq!(r.get(id, Field::Removed), Some(&show));
            assert_eq!(r.get(id, Field::Label), Some(&name));
            assert_eq!(r.edit(id, Change::GainDb(0)).unwrap().stamp.clock.get(), 5);
        }
    }
}
