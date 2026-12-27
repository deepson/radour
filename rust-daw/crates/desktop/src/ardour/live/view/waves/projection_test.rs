// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-06/07. Reproject a long edited utterance at fractional zoom. Use the
//! real display decoder and worker. Never report these durations as UI FPS.
use super::{
    Arc, Cache, Grid,
    clips::{Curve, Shape},
    tests::file,
};

pub(super) fn shape(length: i64) -> Shape {
    let curve = |mode: &str, points| {
        Arc::new(Curve {
            mode: mode.into(),
            points,
            knots: vec![],
            upper: 2.,
        })
    };
    let changes = |n: i64, modulus: i64| {
        (0..=n)
            .map(|i| {
                (
                    i * length / n,
                    0.1 + (i * 13 % modulus) as f64 / modulus as f64,
                )
            })
            .collect()
    };
    Shape {
        name: "test".into(),
        tags: String::new(),
        rgroup: 0,
        effects: 0,
        sources: vec![],
        locked: false,
        position_locked: false,
        sync: None,
        limit: length,
        layer: 0,
        opaque: true,
        inverse: [None, None],
        fade_in: curve("spline", vec![(0, 0.), (1031, 0.2), (4105, 1.)]),
        fade_out: curve("spline", vec![(0, 1.), (242, 0.6), (2011, 0.)]),
        env: curve("linear", changes(81, 37)),
        in_on: true,
        out_on: true,
        enabled: true,
        fades: true,
        show_fades: true,
        trim: Some((1345, curve("log", changes(21, 17)))),
        fader: Some((1345, curve("gain", changes(287, 31)))),
    }
}

#[test]
#[ignore = "run in release on an idle machine with --nocapture"]
fn project_zoom_series() {
    use std::time::Instant;
    let frames = 44100 * 60;
    let (_dir, mut job, samples) = file(frames + 3);
    drop(samples);
    let mut cache = Cache::default();
    for mode in ["dry", "fades", "automated", "edited"] {
        let mut state = shape(frames as i64);
        if mode == "fades" {
            state.enabled = false;
            state.trim = None;
            state.fader = None;
        }
        job.shape = (mode != "dry").then(|| Arc::new(state));
        let mut times = vec![];
        let mut digest = sha2::Sha256::new();
        use sha2::Digest;
        for i in 0..=16 {
            if mode == "edited" {
                let state = Arc::make_mut(job.shape.as_mut().unwrap());
                Arc::make_mut(&mut state.env).points[40].1 = i as f64 / 17.;
            }
            job.grid = Grid::crop(-(i * 7501), frames, 3, frames as i64 - i * 15023, 3840).unwrap();
            let start = Instant::now();
            let result = cache.project(&job).unwrap();
            times.push(start.elapsed().as_micros());
            for c in result.iter() {
                for v in [c.lo, c.hi, c.rms] {
                    assert!(v.is_finite());
                    digest.update(v.to_le_bytes());
                }
            }
        }
        let first = times.remove(0);
        times.sort_unstable();
        println!(
            "projection {mode} first_us={first} p50_us={} max_us={} sha256={:x}",
            times[7],
            times[15],
            digest.finalize()
        );
    }
}

fn assert_cold_matches(cache: &mut Cache, job: &super::Job) {
    let a = cache.project(job).unwrap();
    let b = Cache::default().project(job).unwrap();
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
        assert_eq!((x.lo, x.hi, x.rms), (y.lo, y.hi, y.rms), "column {i}");
    }
}

#[test]
fn cached_zoom_tracks_edits_not_metadata() {
    let length = 262147;
    let (_directory, mut job, _samples) = file(length + 3);
    job.shape = Some(Arc::new(shape(length as i64)));
    let cache = &mut Cache::default();
    let held = |cache: &Cache| -> Vec<_> {
        cache
            .blocks
            .iter()
            .map(|(_, _, _, pos, block)| {
                (*pos, block.prepared.as_ref().map(|p| p.data.data.as_ptr()))
            })
            .collect()
    };
    cache.project(&job).unwrap();
    let before = held(cache);
    assert_eq!(before.len(), 9);
    job.grid = Grid::crop(0, length, 3, length as i64, 1901).unwrap();
    assert_cold_matches(cache, &job);
    assert_eq!(held(cache), before);
    let s = Arc::make_mut(job.shape.as_mut().unwrap());
    s.name.push('!');
    s.opaque = false;
    s.layer += 1;
    s.sync = Some(11);
    assert_cold_matches(cache, &job);
    assert_eq!(held(cache), before);

    // A gain knot half way through this region cannot change a different
    // block 100000 samples away. Check both reuse and recomputation.
    let s = Arc::make_mut(job.shape.as_mut().unwrap());
    Arc::make_mut(&mut s.env).points[40].1 = 2.0;
    assert_cold_matches(cache, &job);
    let edited = held(cache);
    assert_ne!(before, edited);
    assert_eq!(before[1], edited[1]);
    assert_eq!(before[7], edited[7]);
    for i in 0..10 {
        let sh = Arc::make_mut(job.shape.as_mut().unwrap());
        match i {
            0 => sh.trim.as_mut().unwrap().0 += 1,
            1 => sh.fader.as_mut().unwrap().0 += 1,
            2 => Arc::make_mut(&mut sh.fade_out).points[1].1 = 0.86,
            3 => Arc::make_mut(&mut sh.fade_in).points[1].1 = 0.05,
            4 => sh.enabled = false,
            5 => sh.in_on = false,
            6 => sh.out_on = false,
            7 => sh.fader = None,
            8 => sh.trim = None,
            _ => sh.fades = false,
        }
        assert_cold_matches(cache, &job);
    }
    assert!(cache.recent.len() <= 8);
}

#[test]
fn cropped_shaped_blocks_match_cold_reads_both_channels() {
    let (_dir, mut job, _) = file(138107);
    job.shape = Some(Arc::new(shape(138104)));
    let mut cache = Cache::default();
    for ch in [0, 1] {
        job.source.channel = ch;
        for (start, frames, offset, span, width) in [
            (0, 138104, 3, 138104, 1919),
            (-63, 138104, 3, 137701, 533),
            (-32710, 138104, 3, 140, 1300),
            (-32000, 138104, 3, 40555, 757),
            (0, 137204, 903, 137204, 2029),
            (0, 138104, 3, 138104, 3),
            (-131057, 138104, 3, 234, 331),
        ] {
            job.grid = Grid::crop(start, frames, offset, span, width).unwrap();
            assert_cold_matches(&mut cache, &job);
        }
    }
}

#[test]
fn new_session_drops_replaced_audio_at_the_same_path() {
    let (_dir, mut job, _) = file(512);
    let mut cache = Cache::default();
    job.shape = Some(Arc::new(shape(509)));
    let old = cache.project(&job).unwrap();
    let mut audio = std::fs::read(&job.source.file).unwrap();
    // hound writes float32 samples at the end of the fixture.
    let pcm = audio.len() - 512 * 8;
    audio[pcm..].fill(0);
    std::fs::write(&job.source.file, audio).unwrap();
    job.generation += 1;
    let new = cache.project(&job).unwrap();
    assert!(old.iter().any(|c| c.rms > 0.));
    assert!(new.iter().all(|c| c.rms == 0. && c.hi == 0. && c.lo == 0.));
}

#[test]
fn window_includes_spline_neighbours_and_fractional_knots() {
    let original = Curve {
        points: vec![
            (0, 0.),
            (1, 0.2),
            (2, 0.3),
            (3, 0.42),
            (4, 0.61),
            (6, 0.8),
            (7, 1.),
        ],
        knots: vec![0., 1.1, 2.4, 3.8, 4.2, 6.3, 7.],
        mode: "spline".into(),
        upper: 1.,
    };
    for i in 0..original.points.len() {
        let mut other = original.clone();
        other.points[i].1 += 0.07;
        for start in -3..10 {
            for end in start + 1..11 {
                if original.same_window(&other, start, end) {
                    for j in start..end {
                        assert_eq!(original.at(j), other.at(j));
                    }
                }
            }
        }
        if i == 1 || i == 4 {
            assert_ne!(original.at(3), other.at(3));
            assert!(!original.same_window(&other, 3, 4));
        }
    }
    let mut other = original.clone();
    other.knots[2] = 2.1;
    assert!(!original.same_window(&other, 3, 4));
}

#[test]
fn runs_match_single_sample_lookup_at_fractional_and_coincident_events() {
    for mode in ["linear", "step", "gain", "log", "spline"] {
        for n in 0..=8 {
            let mut curve = Curve {
                points: vec![
                    (-9, 0.),
                    (0, 0.1),
                    (12, 0.8),
                    (12, 0.4),
                    (13, 0.4),
                    (27, 0.),
                    (28, 1.),
                    (101, 2.),
                ],
                knots: vec![-9., 0., 11.6, 12.2, 12.51, 26.99, 28., 101.],
                mode: mode.into(),
                upper: 2.,
            };
            curve.points.truncate(n);
            curve.knots.truncate(n);
            for _ in 0..2 {
                let mut g = [0.3; 141];
                curve.multiply(-15, &mut g);
                for (j, v) in g.iter().copied().enumerate() {
                    let t = j as i64 - 15;
                    assert_eq!(v.to_bits(), (0.3 * curve.at(t)).to_bits(), "{mode} {t} {n}");
                }
                curve.knots.clear();
            }
        }
    }
}

#[test]
fn projection_preserves_overlapping_fades_and_sample_order_across_chunks() {
    for len in [1024, 2012, 4105, 5509, 6242, 8100] {
        let mut state = shape(len);
        for on in 0..8 {
            state.in_on = on & 1 != 0;
            state.out_on = on & 2 != 0;
            state.enabled = on & 4 != 0;
            let at = 7;
            let mut data = vec![-0.625_f32; (len - at) as usize];
            state.apply(at, len, &mut data);
            for (j, x) in data.iter().enumerate() {
                let t = j as i64 + at;
                let scalar = -0.625 * state.factor(t, len);
                assert_eq!(x.to_bits(), scalar.to_bits(), "at {t} of {len}, flags {on}");
            }
        }
    }
}
