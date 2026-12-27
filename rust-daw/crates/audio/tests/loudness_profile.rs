// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::loudness::{
    ChannelRole::*,
    LoudnessError::*,
    LoudnessMeter,
    profile::{LoudnessProfile, ProfilePoint, ProfileSummary},
};
use std::f64::consts::TAU;

#[path = "support/realtime.rs"]
mod realtime;

fn profile(
    rate: u32,
    channels: u16,
    start: u64,
    data: &[f32],
) -> (Vec<ProfilePoint>, ProfileSummary) {
    let mut m = LoudnessProfile::new(rate, channels, start).unwrap();
    let mut points = Vec::new();
    m.push_interleaved(data, |point| points.push(point))
        .unwrap();
    let result = m.finish(|point| points.push(point));
    (points, result)
}

#[test]
fn empty_and_single_sample_ranges_never_invent_a_window() {
    let (points, total) = profile(48000, 1, 2000, &[]);
    assert_eq!(total.start, total.end);
    assert_eq!(total.points, 0);
    assert_eq!(total.full_scale_samples, 0);
    assert_eq!(total.peak_frame, None);
    assert_eq!(total.peak_channel, None);
    assert_eq!(total.sample_peak_dbfs, None);
    assert!(points.is_empty());

    let (points, total) = profile(48000, 1, u64::MAX - 1, &[-1.0]);
    assert_eq!(total.points, 1);
    assert_eq!(total.end, u64::MAX);
    assert_eq!(total.peak_frame, Some(u64::MAX - 1));
    assert_eq!(total.peak_channel, Some(0));
    assert_eq!(total.sample_peak_dbfs, Some(0.0));
    assert_eq!(total.full_scale_samples, 1);
    assert!(points[0].partial);
    assert_eq!(points[0].momentary_lufs, None);
    assert_eq!(points[0].short_term_lufs, None);
}

#[test]
fn interval_and_global_max_use_first_occurrence_and_count_all_channels() {
    let start = 1 << 55;
    let mut pcm = vec![0.0; 3204];
    pcm[1598] = 1.0;
    pcm[1599] = -1.0;
    pcm[1601] = -1.25;
    pcm[2500] = 1.25;
    pcm[3201] = 1.25;
    pcm[3203] = 0.99999;
    let (points, total) = profile(8000, 2, start, &pcm);
    assert_eq!(points.len(), 3);
    assert_eq!(total.points, 3);
    assert_eq!(total.end, start + 1602);
    assert_eq!(total.full_scale_samples, 5);
    assert_eq!(total.peak_frame, Some(start + 800));
    assert_eq!(total.peak_channel, Some(1));
    assert_eq!(total.sample_peak_dbfs, Some(20.0 * 1.25_f64.log10()));
    let [a, b, tail] = points.as_slice() else {
        panic!()
    };
    assert_eq!((a.start, a.end, a.partial), (start, start + 800, false));
    assert_eq!((a.peak_frame, a.peak_channel), (Some(start + 799), Some(0)));
    assert_eq!(a.full_scale_samples, 2);
    assert_eq!(a.sample_peak_dbfs, Some(0.0));
    assert_eq!((b.start, b.end, b.partial), (a.end, start + 1600, false));
    assert_eq!(b.peak_frame, total.peak_frame);
    assert_eq!(b.peak_channel, Some(1));
    assert_eq!(b.full_scale_samples, 2);
    assert_eq!(
        (tail.start, tail.end, tail.partial),
        (b.end, total.end, true)
    );
    assert_eq!(tail.peak_frame, Some(b.end));
    assert_eq!(tail.full_scale_samples, 1);
    pcm[3203] = -2.0;
    let (_, louder) = profile(8000, 2, start, &pcm);
    assert_eq!(louder.peak_frame, Some(total.end - 1));
    assert_eq!(louder.full_scale_samples, 6);
}

#[test]
fn silent_windows_are_missing_while_quiet_programme_is_measured() {
    let mut pcm = vec![0.0; 8000 * 7];
    for (i, sample) in pcm[..24000].iter_mut().enumerate() {
        *sample = (0.00001 * (TAU * i as f64 / 8.0).sin()) as f32;
    }
    let (points, total) = profile(8000, 1, 0, &pcm);
    assert_eq!(total.points, 70);
    assert!(!points.iter().any(|p| p.partial));
    for (i, p) in points.iter().enumerate() {
        assert_eq!(p.momentary_lufs.is_some(), (3..33).contains(&i));
        assert_eq!(p.short_term_lufs.is_some(), (29..59).contains(&i));
        assert_eq!(p.sample_peak_dbfs.is_some(), i < 30);
        assert_eq!(p.peak_frame.is_some(), i < 30);
        assert_eq!(p.peak_channel.is_some(), i < 30);
        assert_eq!(p.full_scale_samples, 0);
    }
    assert!(points[29].momentary_lufs.unwrap() < -70.0);
    assert!(points[29].short_term_lufs.unwrap() < -70.0);
}

#[test]
fn lfe_has_peaks_without_loudness() {
    let mut m = LoudnessProfile::with_roles(8000, &[Front, Lfe, Surround], 41).unwrap();
    let mut n = 0;
    m.push_planar(&[&[0.0; 24000], &[-1.0; 24000], &[0.0; 24000]], |p| {
        assert_eq!(p.momentary_lufs, None);
        assert_eq!(p.short_term_lufs, None);
        assert_eq!(p.peak_frame, Some(p.start));
        assert_eq!(p.peak_channel, Some(1));
        assert_eq!(p.full_scale_samples, 800);
        n += 1;
    })
    .unwrap();
    assert_eq!(n, 30);
    let summary = m.finish(|_| panic!("duplicate final interval"));
    assert_eq!(summary.full_scale_samples, 24000);
    assert_eq!(summary.peak_frame, Some(41));
}

#[test]
fn mixed_block_shapes_keep_exact_power_time_and_peaks_across_odd_rates() {
    for rate in [8001, 11025, 44100, 48000] {
        let start = 83423;
        let n = rate as usize * 4 + 1;
        let left: Vec<_> = (0..n)
            .map(|i| (0.25 * (TAU * 447.0 * i as f64 / rate as f64).sin()) as f32)
            .collect();
        let right: Vec<_> = (0..n)
            .map(|i| (0.7 * (TAU * 2099.0 * i as f64 / rate as f64).sin()) as f32)
            .collect();
        let pcm: Vec<_> = (0..n).flat_map(|i| [left[i], right[i]]).collect();
        let (reference, expected) = profile(rate, 2, start, &pcm);
        let mut m = LoudnessProfile::new(rate, 2, start).unwrap();
        let mut points = Vec::new();
        let mut sink = |p| points.push(p);
        let mut at = 0;
        for (i, size) in [1, 7, 8192, 65, 4096, 3].into_iter().cycle().enumerate() {
            let end = n.min(at + size);
            if i % 2 == 0 {
                m.push_interleaved(&pcm[at * 2..end * 2], &mut sink)
                    .unwrap();
            } else {
                m.push_planar(&[&left[at..end], &right[at..end]], &mut sink)
                    .unwrap();
            }
            at = end;
            if end == n {
                break;
            }
        }
        let total = m.finish(sink);
        assert_eq!(points, reference);
        assert_eq!(total, expected);
        assert_eq!(total.points, 41);
        for (i, p) in points[..40].iter().enumerate() {
            let at = |i: usize| start + (i as u64 * u64::from(rate) + 5) / 10;
            assert_eq!((p.start, p.end, p.partial), (at(i), at(i + 1), false));
        }
        let tail = &points[40];
        assert_eq!((tail.end - tail.start, tail.partial), (1, true));
        assert_eq!((tail.momentary_lufs, tail.short_term_lufs), (None, None));
        let mut full = LoudnessMeter::new(rate, 2).unwrap();
        full.push_interleaved(&pcm).unwrap();
        let levels = full.finish();
        assert_eq!(levels.momentary_lufs, points[39].momentary_lufs);
        assert_eq!(levels.short_term_lufs, points[39].short_term_lufs);
        assert_eq!(levels.sample_peak_dbfs, total.sample_peak_dbfs);
        for (values, max) in [
            (
                points.iter().map(|p| p.momentary_lufs).collect::<Vec<_>>(),
                levels.max_momentary_lufs,
            ),
            (
                points.iter().map(|p| p.short_term_lufs).collect(),
                levels.max_short_term_lufs,
            ),
        ] {
            assert_eq!(values.into_iter().flatten().reduce(f64::max), max);
        }
    }
}

#[test]
fn malformed_block_is_atomic_even_across_a_pending_interval() {
    let start = 1234567;
    let mut m = LoudnessProfile::new(8000, 2, start).unwrap();
    let never = |_| panic!("unexpected output");
    m.push_interleaved(&[0.5; 1598], never).unwrap();
    m.push_interleaved(&[], never).unwrap();
    m.push_planar(&[&[], &[]], never).unwrap();
    let mut data = [1.0; 4000];
    data[3999] = f32::NAN;
    assert_eq!(
        m.push_interleaved(&data, never),
        Err(NonFiniteSample {
            frame: start + 799 + 1999,
            channel: 1
        })
    );
    assert_eq!(m.push_interleaved(&data[..3999], never), Err(BlockShape));
    assert_eq!(m.push_planar(&[&[1.0], &[]], never), Err(BlockShape));
    assert_eq!(m.push_planar(&[], never), Err(BlockShape));
    let mut output = vec![];
    m.push_planar(&[&[0.5], &[0.5]], |p| output.push(p))
        .unwrap();
    let total = m.finish(never);
    assert_eq!((output, total), profile(8000, 2, start, &[0.5; 1600]));

    let mut last = LoudnessProfile::new(8000, 1, u64::MAX - 1).unwrap();
    assert_eq!(last.push_interleaved(&[1., 2.], never), Err(FrameOverflow));
    assert_eq!(last.finish(never).points, 0);
    assert!(matches!(
        LoudnessProfile::new(8000, 4, 0),
        Err(RolesRequired)
    ));
    assert!(matches!(LoudnessProfile::new(0, 2, 0), Err(InvalidRate)));
}

#[test]
fn streaming_has_no_allocations_or_history_growth_after_construction() {
    let mut profile = LoudnessProfile::new(8000, 2, 0).unwrap();
    let block = [0.2, -0.5, 0.3, -0.8].repeat(400);
    let mut seen = 0;
    let operations = realtime::measure(|| {
        for _ in 0..600 {
            profile
                .push_interleaved(&block, |p| {
                    assert!(!p.partial);
                    seen += 1;
                })
                .unwrap();
        }
    });
    assert_eq!(operations, 0);
    assert_eq!(seen, 600);
    let summary = profile.finish(|_| panic!());
    assert_eq!(summary.points, 600);
}
