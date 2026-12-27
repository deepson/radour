// SPDX-License-Identifier: GPL-3.0-or-later
//! Control worker completion explicitly so that queue pressure, cancellation
//! and the preview handoff are deterministic without a window or sleeps.
use super::*;

fn manual_pool() -> (Pool, Receiver<Job>, SyncSender<Answer>) {
    let (jobs, rx) = mpsc::sync_channel(1);
    let (tx, done) = mpsc::sync_channel(1);
    (Pool::with_worker(jobs, done), rx, tx)
}

fn finish(job: Job, tx: &SyncSender<Answer>, pool: &mut Pool) {
    let result = Cache::default().project(&job);
    tx.try_send((job.key, job.guard, result)).unwrap();
    assert!(pool.poll());
}

#[::core::prelude::v1::test]
fn aligned_motion_keeps_in_flight_columns_until_the_exact_reply() {
    let (_dir, j, _) = tests::file(1003);
    let (mut pool, rx, tx) = manual_pool();
    let grid = |start| Grid::crop(start, 1000, 3, 2000, 400).unwrap();
    let request = |pool: &mut Pool, x| {
        pool.request(&j.key, &j.key, &j.source, (j.rate, None), grid(x), None);
    };
    request(&mut pool, 0);
    let job = rx.try_recv().unwrap();
    for x in (5..=500).step_by(5) {
        request(&mut pool, x);
    }
    assert_eq!(pool.submitted, 1);
    assert!(!job.guard.load(Ordering::Relaxed));
    assert!(rx.try_recv().is_err());
    finish(job, &tx, &mut pool);
    assert_eq!(pool.entries[&j.key].grid, grid(500));
    assert_eq!(pool.counts(), [0, 1, 0]);
    request(&mut pool, 501);
    assert_eq!(pool.submitted, 2);
    assert_eq!(rx.try_recv().unwrap().grid, grid(501));
}

#[::core::prelude::v1::test]
fn deferred_envelope_edit_hides_the_probe_and_retries_with_the_preview() {
    let (_dir, j, _) = tests::file(1003);
    let (mut pool, rx, tx) = manual_pool();
    let grid = Grid::crop(25, 1000, 3, 2000, 400).unwrap();
    let mut shape = projection_test::shape(1000);
    shape.fades = false;
    shape.trim = None;
    shape.fader = None;
    shape.env = Arc::new(clips::Curve {
        points: vec![(0, 1.)],
        knots: vec![],
        mode: "linear".into(),
        upper: 2.,
    });
    let old = Arc::new(shape);
    pool.request(
        &j.key,
        &j.key,
        &j.source,
        (j.rate, Some(old.clone())),
        grid,
        None,
    );
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    pool.hover = Some(Hover {
        key: j.key.clone(),
        grid,
        point: point(px(30.), px(4.)),
        scale: Scale {
            start: 0,
            span: 2000,
            width: 400.,
            left: 0.,
            dpi: 1.,
        },
        gain: 1.,
    });
    let before = pool.probe().unwrap();
    assert!(before.rms > 0.);
    let preview = pool.entries[&j.key]
        .result()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    let other = ("other".to_string(), 0);
    pool.request(&other, &other, &j.source, (j.rate, None), grid, None);
    let mut edited = old;
    Arc::make_mut(&mut Arc::make_mut(&mut edited).env).points[0].1 = 0.25;
    let request = |pool: &mut Pool| {
        pool.request(
            &j.key,
            &j.key,
            &j.source,
            (j.rate, Some(edited.clone())),
            grid,
            Some((grid, preview.clone())),
        );
        assert!(pool.probe().is_none(), "old gain under a stationary cursor");
        let entry = &pool.entries[&j.key];
        assert!(entry.result().is_none());
        assert!(Arc::ptr_eq(&entry.preview.as_ref().unwrap().1, &preview));
    };
    request(&mut pool);
    assert_eq!(pool.counts(), [2, 0, 0]);
    assert_eq!(pool.submitted, 2);
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    request(&mut pool);
    assert_eq!(pool.submitted, 3);
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    let after = pool.probe().unwrap();
    assert_eq!(after.high, before.high * 0.25);
    assert_eq!(after.low, before.low * 0.25);
    assert_eq!(after.rms, before.rms * 0.25);
    assert!(pool.entries[&j.key].preview.is_none());
}

#[::core::prelude::v1::test]
fn late_zoom_reply_cannot_replace_the_new_phase_or_drop_its_preview() {
    let (_dir, j, _) = tests::file(1003);
    let (mut pool, rx, tx) = manual_pool();
    let grid = |start| Grid::crop(start, 1000, 3, 2000, 400).unwrap();
    pool.request(&j.key, &j.key, &j.source, (j.rate, None), j.grid, None);
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    let request = |pool: &mut Pool, x| {
        pool.request(&j.key, &j.key, &j.source, (j.rate, None), grid(x), None);
    };
    request(&mut pool, 25);
    let old = rx.try_recv().unwrap();
    let late = Cache::default().project(&old);
    request(&mut pool, 26);
    assert!(old.guard.load(Ordering::Relaxed));
    tx.try_send((old.key, old.guard, late)).unwrap();
    assert!(!pool.poll());
    let e = &pool.entries[&j.key];
    assert!(e.result().is_none());
    assert_eq!(e.preview.as_ref().unwrap().0, j.grid);
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    let e = &pool.entries[&j.key];
    let exact = e.result().unwrap().as_ref().unwrap();
    assert!(e.preview.is_none());
    assert_eq!(exact.len(), 201);
    assert_eq!(e.grid, grid(26));
}

#[::core::prelude::v1::test]
fn overview_and_sample_trace_survive_repeated_zoom_on_antiphase_fades() {
    let (_dir, j, samples) = tests::file(2051);
    let shape = Arc::new(projection_test::shape(2048));
    let scalar: Vec<_> = samples[3..]
        .iter()
        .enumerate()
        .map(|(i, v)| v * shape.factor(i as i64, 2048))
        .collect();
    let (mut pool, rx, tx) = manual_pool();
    let mut checked = 0;
    let mut max_error = 0.0_f32;
    for _ in 0..6 {
        for (start, span, width) in [
            (0, 2048, 311),
            (0, 2048, 2061),
            (0, 2048, 3840),
            (2048, 4096, 622),
        ] {
            let grid = Grid::crop(start, 2048, 3, span, width).unwrap();
            pool.entries.clear(); // simulate leaving the editor for several frames
            for channel in 0..2 {
                let key = (j.key.0.clone(), channel);
                let mut src = j.source.clone();
                src.channel = channel as u16;
                pool.request(&key, &key, &src, (j.rate, Some(shape.clone())), grid, None);
                if let Ok(job) = rx.try_recv() {
                    finish(job, &tx, &mut pool);
                }
                let data = pool.entries[&key].result().unwrap().as_ref().unwrap();
                assert_eq!(data.len(), if grid.trace() { 2048 } else { 311 });
                for (i, c) in data.iter().enumerate() {
                    let range = if grid.trace() {
                        i..i + 1
                    } else {
                        (i * 2048).div_ceil(311)..((i + 1) * 2048).div_ceil(311)
                    };
                    let values = &scalar[range];
                    let lo = values.iter().copied().fold(f32::INFINITY, f32::min);
                    let hi = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let rms = (values.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>()
                        / values.len() as f64)
                        .sqrt() as f32;
                    assert_eq!(
                        (c.lo, c.hi),
                        if channel == 0 { (lo, hi) } else { (-hi, -lo) }
                    );
                    assert!(c.rms.is_finite());
                    max_error = max_error.max((rms - c.rms).abs());
                    checked += 1;
                }
            }
        }
    }
    eprintln!(
        "checked={checked} max_rms_error={max_error} jobs={}",
        pool.submitted
    );
    assert!(max_error <= 1e-7);
    assert_eq!(pool.submitted, 4);
    assert_eq!(pool.overviews.exact, 44);
}

#[::core::prelude::v1::test]
fn committing_a_dragged_copy_keeps_both_channels_after_the_source_scrolls_away() {
    let (_dir, mut j, _) = tests::file(1003);
    let (mut pool, rx, tx) = manual_pool();
    let drag = |ch| ("copy:source".to_string(), ch);
    let dest = |ch| ("new".to_string(), ch);
    let mut shape = projection_test::shape(1000);
    shape.enabled = false;
    shape.fades = false;
    shape.trim = None;
    shape.fader = Some((
        500,
        Arc::new(clips::Curve {
            points: vec![(500, 0.5)],
            knots: vec![],
            mode: "linear".into(),
            upper: 2.,
        }),
    ));
    let shape = Arc::new(shape);
    let grid = Grid::crop(25, 1000, 3, 2000, 400).unwrap();
    // Only the moving overlay remains. The destination fader is already
    // rendered on the left, while the right still shows dry preview data.
    pool.request(
        &j.key,
        &drag(0),
        &j.source,
        (j.rate, Some(shape.clone())),
        grid,
        None,
    );
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    j.source.channel = 1;
    j.key.1 = 1;
    j.grid = grid;
    let dry = Cache::default().project(&j).unwrap();
    pool.request(
        &j.key,
        &drag(1),
        &j.source,
        (j.rate, Some(shape.clone())),
        grid,
        Some((grid, dry.clone())),
    );
    let pending = rx.try_recv().unwrap();
    let late = Cache::default().project(&pending);
    pool.seed_copy("source", "new");
    let left = pool.entries[&dest(0)]
        .result()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    let right = &pool.entries[&dest(1)];
    assert!(right.result().is_none());
    assert!(Arc::ptr_eq(&right.preview.as_ref().unwrap().1, &dry));
    assert!(pending.guard.load(Ordering::Relaxed));
    tx.try_send((pending.key, pending.guard, late)).unwrap();
    assert!(!pool.poll());
    assert!(pool.entries[&dest(1)].result().is_none());
    pool.request(
        &dest(1),
        &dest(1),
        &j.source,
        (j.rate, Some(shape.clone())),
        grid,
        Some((grid, dry.clone())),
    );
    finish(rx.try_recv().unwrap(), &tx, &mut pool);
    let right = pool.entries[&dest(1)].result().unwrap().as_ref().unwrap();
    for ((a, b), c) in left.iter().zip(right.iter()).zip(dry.iter()) {
        assert_eq!((a.lo, a.hi, a.rms), (-b.hi, -b.lo, b.rms));
        assert_eq!((b.lo, b.hi, b.rms), (c.lo * 0.5, c.hi * 0.5, c.rms * 0.5));
    }
    pool.entries.clear();
    j.source.channel = 0;
    pool.request(
        &dest(0),
        &dest(0),
        &j.source,
        (j.rate, Some(shape)),
        grid,
        None,
    );
    assert!(rx.try_recv().is_err());
    assert!(Arc::ptr_eq(
        pool.entries[&dest(0)].result().unwrap().as_ref().unwrap(),
        &left
    ));
}

#[::core::prelude::v1::test]
fn edits_outside_the_crop_keep_the_trace_but_invalidate_the_wide_view() {
    let (_dir, j, samples) = tests::file(65539);
    let mut shape = projection_test::shape(65536);
    shape.trim = None;
    shape.fader = None;
    shape.env = Arc::new(clips::Curve {
        points: (0..=65536).step_by(8).map(|i| (i, 1.)).collect(),
        knots: vec![],
        mode: "step".into(),
        upper: 2.,
    });
    Arc::make_mut(&mut shape.env)
        .points
        .insert(32760 / 8 + 1, (32761, 1.));
    let mut shape = Arc::new(shape);
    let (mut pool, rx, tx) = manual_pool();
    let wide = Grid::crop(0, 65536, 3, 65536, 512).unwrap();
    let close = Grid::crop(-32761, 65536, 3, 16, 480).unwrap();
    let request = |pool: &mut Pool, grid, s: &Arc<clips::Shape>| {
        pool.request(
            &j.key,
            &j.key,
            &j.source,
            (j.rate, Some(s.clone())),
            grid,
            None,
        );
        if let Ok(job) = rx.try_recv() {
            finish(job, &tx, pool);
        }
        pool.entries[&j.key]
            .result()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone()
    };
    let before = request(&mut pool, wide, &shape);
    let trace = request(&mut pool, close, &shape);
    let change = Arc::make_mut(&mut shape);
    change.layer += 1;
    change.name.push('!');
    Arc::make_mut(&mut change.fade_in).points[1].1 = 0.9;
    Arc::make_mut(&mut change.env).points[100].1 = 0.1;
    assert!(Arc::ptr_eq(&trace, &request(&mut pool, close, &shape)));
    pool.entries.clear();
    assert!(Arc::ptr_eq(&trace, &request(&mut pool, close, &shape)));
    assert_eq!(pool.submitted, 2);
    // Populate another crop under the edit. Never retag a wider, older
    // projection using only the gain equality of the current window.
    request(
        &mut pool,
        Grid::crop(-32763, 65536, 3, 11, 330).unwrap(),
        &shape,
    );
    let after = request(&mut pool, wide, &shape);
    assert_eq!(pool.submitted, 4);
    assert_ne!(before[6].rms, after[6].rms);
    for (i, c) in after.iter().enumerate() {
        let start = i * 128;
        let reference: Vec<_> = (start..start + 128)
            .map(|t| samples[t + 3] * shape.factor(t as i64, 65536))
            .collect();
        let correct = Stats::read(&reference).finish(128, 1.);
        assert_eq!((c.lo, c.hi, c.rms), (correct.lo, correct.hi, correct.rms));
    }
    let trace = request(&mut pool, close, &shape);
    // The sample just left of the visible edge contributes to the line.
    let change = Arc::make_mut(&mut shape);
    Arc::make_mut(&mut change.env).points[32760 / 8].1 = 0.25;
    let revised = request(&mut pool, close, &shape);
    assert_eq!(revised[0].lo, trace[0].lo * 0.25);
}
