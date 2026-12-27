// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::read_ahead::{Error, FillError, Worker, prepare};
#[path = "support/realtime.rs"]
mod realtime;

fn supply(worker: &mut Worker, base: f32) -> bool {
    worker
        .fill(|channel, at, buf| {
            for (i, sample) in buf.iter_mut().enumerate() {
                *sample = base + (at + i as i64) as f32 + 100. * channel as f32;
            }
            Ok::<usize, ()>(buf.len())
        })
        .unwrap()
}

#[test]
fn generation_miss_must_not_replay_the_old_tail_on_a_smaller_period() {
    let (mut worker, mut playback) = prepare(2, 8, 2).unwrap();
    let old = worker.locate(0).unwrap();
    assert!(supply(&mut worker, 10.));
    let current = worker.locate(0).unwrap();
    assert!(supply(&mut worker, 20.));
    assert!(!supply(&mut worker, 20.));
    let mut left = [42.; 2];
    let mut right = [42.; 2];
    assert_eq!(
        playback.render(old, 7, &mut [&mut left, &mut right]),
        Err(Error::Replaced)
    );
    assert_eq!((left, right), ([0.; 2], [0.; 2]));
    left.fill(42.);
    right.fill(42.);
    assert_eq!(
        playback.render(old, 7, &mut [&mut left[..1], &mut right[..1]]),
        Err(Error::Replaced),
        "old tail became audible again: {left:?} {right:?}"
    );
    assert_eq!((left[0], right[0]), (0., 0.));
    assert!(supply(&mut worker, 20.));
    playback
        .render(current, 7, &mut [&mut left, &mut right])
        .unwrap();
    assert_eq!((left, right), ([27., 28.], [127., 128.]));
}

#[test]
fn invalid_prime_at_the_exclusive_time_limit_keeps_the_last_readable_frame() {
    let (mut worker, mut playback) = prepare(1, 8, 2).unwrap();
    let pass = worker.locate(i64::MAX - 8).unwrap();
    worker
        .fill::<()>(|_, _, samples| {
            samples.fill(0.75);
            Ok(samples.len())
        })
        .unwrap();
    assert_eq!(playback.prime(pass, i64::MAX), Err(Error::InvalidPosition));
    let mut out = [42.];
    playback
        .render(pass, i64::MAX - 1, &mut [&mut out])
        .unwrap();
    assert_eq!(out, [0.75]);
}

#[test]
fn a_reader_unwinding_mid_page_cannot_shrink_the_pool_permanently() {
    let (mut worker, mut playback) = prepare(2, 8, 2).unwrap();
    worker.locate(0).unwrap();
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = worker.fill::<()>(|channel, _, out| {
            out.fill(-333.);
            if channel == 1 {
                std::panic::resume_unwind(Box::new("synthetic reader interruption"));
            }
            Ok(out.len())
        });
    }));
    assert!(failure.is_err());
    let current = worker.locate(5).unwrap();
    assert!(supply(&mut worker, 10.));
    assert!(supply(&mut worker, 10.), "lost second page after unwind");
    assert!(!supply(&mut worker, 10.));
    let mut a = [0.; 2];
    let mut b = [0.; 2];
    playback.render(current, 12, &mut [&mut a, &mut b]).unwrap();
    assert_eq!((a, b), ([22., 23.], [122., 123.]));
}

#[test]
fn terminal_producer_exit_is_not_retryable_starvation_after_draining() {
    let (mut worker, mut playback) = prepare(1, 8, 2).unwrap();
    let pass = worker.locate(0).unwrap();
    assert!(supply(&mut worker, 10.));
    drop(worker);
    let mut output = [42.; 8];
    playback.render(pass, 0, &mut [&mut output]).unwrap();
    assert_eq!(output, [10., 11., 12., 13., 14., 15., 16., 17.]);
    let mut result = Ok(());
    let ops = realtime::measure(|| {
        result = playback.render(pass, 8, &mut [&mut output]);
    });
    assert_eq!(ops, 0);
    assert_eq!(output, [0.; 8]);
    assert_eq!(result, Err(Error::Replaced));
}

#[test]
fn detached_consumer_must_not_trigger_more_disk_reads_or_endless_full_retries() {
    for loaded in 0..=2 {
        let (mut worker, playback) = prepare(1, 8, 2).unwrap();
        worker.locate(0).unwrap();
        for _ in 0..loaded {
            assert!(supply(&mut worker, 10.));
        }
        drop(playback);
        let mut calls = 0;
        let result = worker.fill::<()>(|_, _, out| {
            calls += 1;
            Ok(out.len())
        });
        assert_eq!(calls, 0);
        assert_eq!(result, Err(FillError::Queue(Error::Replaced)));
    }
}

#[test]
fn period_crossing_last_complete_page_is_impossible_even_if_end_fits_in_i64() {
    let (mut worker, mut playback) = prepare(1, 8, 2).unwrap();
    // Exactly one full page and one final address at which a whole
    // worker page cannot be represented.
    let start = i64::MAX - 9;
    let pass = worker.locate(start).unwrap();
    assert!(
        worker
            .fill::<()>(|_, _, out| {
                out.fill(0.75);
                Ok(out.len())
            })
            .unwrap()
    );
    assert_eq!(
        worker.fill::<()>(|_, _, _| unreachable!()),
        Err(FillError::Queue(Error::InvalidPosition))
    );
    let mut block = [42.; 2];
    let cross = playback.render(pass, start + 7, &mut [&mut block]);
    assert_eq!(block, [0.; 2]);
    assert_eq!(cross, Err(Error::InvalidPosition));
    assert_eq!(playback.prime(pass, start + 8), Err(Error::InvalidPosition));
    playback
        .render(pass, start + 7, &mut [&mut block[..1]])
        .unwrap();
    assert_eq!(block, [0.75, 0.]);
}

#[test]
fn terminal_partial_period_is_silent_and_stays_retired() {
    let (mut worker, mut playback) = prepare(1, 8, 2).unwrap();
    let pass = worker.locate(0).unwrap();
    assert!(supply(&mut worker, 10.));
    drop(worker);
    let mut out = [42.; 2];
    let cross = playback.render(pass, 7, &mut [&mut out]);
    assert_eq!(out, [0.; 2]);
    assert_eq!(cross, Err(Error::Replaced));
    assert_eq!(
        playback.render(pass, 7, &mut [&mut out[..1]]),
        Err(Error::Replaced)
    );
    assert_eq!(out, [0.; 2]);
}

#[test]
fn consumer_retiring_in_load_stops_remaining_channels_and_publication() {
    for drop_at in 0..6 {
        let (mut worker, playback) = prepare(6, 8, 2).unwrap();
        let mut endpoint = Some(playback);
        worker.locate(0).unwrap();
        let mut calls = 0;
        let result = worker.fill::<()>(|ch, _, out| {
            if ch == drop_at {
                drop(endpoint.take());
            }
            calls += 1;
            Ok(out.len())
        });
        assert_eq!(result, Err(FillError::Queue(Error::Replaced)));
        assert_eq!(calls, drop_at + 1);
    }
}
