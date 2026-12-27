// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::read_ahead::{Error, FillError, Worker, prepare};
#[path = "support/realtime.rs"]
mod realtime;

fn supply(worker: &mut Worker, stamp: i64) -> bool {
    worker
        .fill(|channel, at, buf| {
            for (i, s) in buf.iter_mut().enumerate() {
                *s = (at + stamp + i as i64) as f32 * if channel == 0 { 1. } else { -1. };
            }
            Ok::<usize, ()>(buf.len())
        })
        .unwrap()
}

#[test]
fn rapid_locates_retire_all_old_pages_without_touching_a_future_pass() {
    let (mut w, mut rt) = prepare(2, 8, 3).unwrap();
    let a = w.locate(21).unwrap();
    while supply(&mut w, 0) {}
    let b = w.locate(21).unwrap();
    let mut left = [42.; 6];
    let mut right = [42.; 6];
    assert_eq!(
        realtime::measure(|| {
            assert_eq!(
                rt.render(b, 21, &mut [&mut left, &mut right]),
                Err(Error::Starved)
            );
            assert_eq!(rt.prime(a, 21), Err(Error::Replaced));
        }),
        0
    );
    assert_eq!((left, right), ([0.; 6], [0.; 6]));
    assert!(supply(&mut w, 50));
    let c = w.locate(21).unwrap();
    assert!(supply(&mut w, 100));
    assert!(supply(&mut w, 100));
    assert!(!supply(&mut w, 100));
    assert_eq!(
        realtime::measure(|| {
            // A two-page request straddles the generation boundary.
            assert_eq!(
                rt.render(b, 26, &mut [&mut left, &mut right]),
                Err(Error::Replaced)
            );
            assert_eq!((left, right), ([0.; 6], [0.; 6]));
            rt.render(c, 26, &mut [&mut left, &mut right]).unwrap();
            assert_eq!(left, [126., 127., 128., 129., 130., 131.]);
            assert_eq!(right, left.map(|x| -x));
            assert_eq!(
                rt.render(c, 26, &mut [&mut left, &mut right]),
                Err(Error::Behind)
            );
        }),
        0
    );
    assert_eq!((left, right), ([0.; 6], [0.; 6]));
}

#[test]
fn a_disk_error_on_channel_two_never_exposes_channel_one() {
    let (mut w, mut rt) = prepare(2, 4, 2).unwrap();
    let pass = w.locate(40).unwrap();
    for received in [0, 2, 7] {
        assert_eq!(
            w.fill(|ch, _, out| {
                out.fill(999.);
                Ok::<_, ()>(if ch == 0 { out.len() } else { received })
            }),
            Err(FillError::Short {
                channel: 1,
                start: 40,
                received
            })
        );
        assert_eq!(rt.prime(pass, 40), Err(Error::Starved));
    }
    assert!(supply(&mut w, 0));
    assert_eq!(
        w.fill(|ch, _, out| {
            out.fill(-555.);
            if ch == 1 { Err("disk") } else { Ok(out.len()) }
        }),
        Err(FillError::Source {
            channel: 1,
            start: 44,
            error: "disk"
        })
    );
    let mut a = [33.; 4];
    let mut b = [33.; 4];
    assert_eq!(
        rt.render(pass, 43, &mut [&mut a, &mut b]),
        Err(Error::Starved)
    );
    assert_eq!((a, b), ([0.; 4], [0.; 4]));
    assert!(supply(&mut w, 0));
    rt.render(pass, 43, &mut [&mut a, &mut b]).unwrap();
    assert_eq!(a, [43., 44., 45., 46.]);
    assert_eq!(b, [-43., -44., -45., -46.]);
}

#[test]
fn invalid_requests_do_not_consume_the_queue() {
    for args in [
        (0, 2, 4),
        (1, 0, 4),
        (65, 1, 2),
        (4, 65536, 512),
        (1, 1, 1),
        (1, usize::MAX, 10),
    ] {
        assert!(prepare(args.0, args.1, args.2).is_err());
    }
    let (mut w, mut rt) = prepare(2, 8, 2).unwrap();
    assert_eq!(w.locate(-1), Err(Error::InvalidPosition));
    assert_eq!(w.locate(i64::MAX), Err(Error::InvalidPosition));
    assert_eq!(
        w.fill::<()>(|_, _, _| unreachable!()),
        Err(FillError::Queue(Error::InvalidPosition))
    );
    let pass = w.locate(2).unwrap();
    let foreign = prepare(2, 8, 2).unwrap().0.locate(2).unwrap();
    assert_eq!(rt.prime(foreign, 2), Err(Error::Replaced));
    assert!(supply(&mut w, 0));
    let mut a = [8.; 8];
    let mut b = [9.; 8];
    assert_eq!(
        rt.render(pass, 2, &mut [&mut a, &mut b[..4]]),
        Err(Error::InvalidBuffer)
    );
    assert_eq!(&b[..4], &[0.; 4]);
    assert_eq!(
        rt.render(pass, i64::MAX, &mut [&mut a, &mut b]),
        Err(Error::InvalidPosition)
    );
    assert_eq!(
        rt.render(pass, 1, &mut [&mut a, &mut b]),
        Err(Error::InvalidPosition)
    );
    rt.render(pass, 2, &mut [&mut a, &mut b]).unwrap();
    assert_eq!(a, [2., 3., 4., 5., 6., 7., 8., 9.]);
    assert_eq!(b, a.map(|x| -x));
}

#[test]
fn threaded_variable_periods_and_skips_match_absolute_sample_time() {
    let (mut w, mut rt) = prepare(2, 509, 5).unwrap();
    let pass = w.locate(17).unwrap();
    let periods = [64usize, 128, 509, 1, 3, 7, 231, 256, 2, 88, 473, 127];
    let n = 8192usize;
    let end = 17 + periods.iter().cycle().take(n).sum::<usize>() + (n / 17) * 7;
    let worker = std::thread::spawn(move || {
        let mut at = 17;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while at < end {
            if supply(&mut w, 0) {
                at += 509
            } else {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now()
            }
        }
        w
    });
    let mut a = [0.; 509];
    let mut b = [0.; 509];
    let mut at = 17;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    for (period, &count) in periods.iter().cycle().take(n).enumerate() {
        if period % 17 == 16 {
            at += 7
        }
        loop {
            let mut answer = Ok(());
            let allocations = realtime::measure(|| {
                answer = rt.render(pass, at as i64, &mut [&mut a[..count], &mut b[..count]]);
            });
            assert_eq!(allocations, 0);
            match answer {
                Ok(()) => break,
                Err(Error::Starved) => {
                    assert!(a[..count].iter().chain(&b[..count]).all(|s| *s == 0.));
                    assert!(std::time::Instant::now() < deadline);
                    // Only the harness retries here. A hardware callback must
                    // return its silent period immediately and advance time.
                    std::thread::yield_now()
                }
                e => panic!("{e:?}"),
            }
        }
        for i in 0..count {
            assert_eq!(a[i], (at + i) as f32);
            assert_eq!(b[i], -a[i]);
        }
        at += count;
    }
    assert_eq!(at, end);
    drop(worker.join().unwrap());
}
