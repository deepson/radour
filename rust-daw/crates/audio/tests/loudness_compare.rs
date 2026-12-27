// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::loudness::{
    LoudnessMeter, LoudnessReport,
    compare::{ComparisonError::*, DurationChange::*, Take::*, plan},
};
use std::f64::consts::TAU;

fn tone(ms: usize, amp: f64) -> Vec<f32> {
    (0..ms * 48)
        .map(|i| (amp * (TAU * i as f64 / 48.0).sin()) as f32)
        .collect()
}

fn measure(samples: &[f32]) -> LoudnessReport {
    let mut meter = LoudnessMeter::new(48000, 1).unwrap();
    meter.push_interleaved(samples).unwrap();
    meter.finish()
}

fn render(samples: &[f32], gain: f64) -> Vec<f32> {
    samples
        .iter()
        .map(|&x| (f64::from(x) * gain) as f32)
        .collect()
}

#[test]
fn longer_and_shorter_are_signed_and_preserve_every_sample() {
    let original = tone(1000, 0.8);
    let alternative = tone(1700, 0.2);
    let a = measure(&original);
    let b = measure(&alternative);
    for (first, second, sign, change) in [(&a, &b, 1, Longer), (&b, &a, -1, Shorter)] {
        let p = plan(first, second, [60, 1], None).unwrap();
        assert_eq!(p.delta_samples, 33600 * sign);
        assert_eq!(p.delta_ms, 700.0 * sign as f64);
        assert_eq!(p.delta_video_frames, 42 * sign);
        assert_eq!(p.change, change);
        assert_eq!(p.a.frames, first.frames);
        assert_eq!(p.b.frames, second.frames);
        assert_eq!(p.target_lufs, b.integrated_lufs.unwrap());
        assert_eq!(p.common_gain_db, 0.0);
    }
    let p = plan(&a, &b, [60, 1], None).unwrap();
    assert!(p.a.gain_db < 0.0);
    assert_eq!(p.b.gain_linear, 1.0);
    let after_a = render(&original, p.a.gain_linear);
    let after_b = render(&alternative, p.b.gain_linear);
    assert_eq!(after_a.len(), original.len());
    assert_eq!(after_b, alternative);
    let check = p.verify(&measure(&after_a), &measure(&after_b)).unwrap();
    assert!(check.residual_lu.abs() < 1e-5);
    assert_eq!(check.ceiling_met, None);
    assert_eq!(check.b.headroom_db, None);
}

#[test]
fn same_take_gets_no_trim_and_stable_json() {
    let a = measure(&tone(400, 0.1));
    let p = plan(&a, &a, [24000, 1001], Some(-1.0)).unwrap();
    assert_eq!(p.change, Equal);
    assert_eq!(p.delta_samples, 0);
    assert_eq!(p.delta_ms, 0.0);
    assert_eq!(p.delta_video_frames, 0);
    assert_eq!(p.a, p.b);
    assert_eq!(p.a.gain_linear, 1.0);
    let again = plan(&a, &a, [24000, 1001], Some(-1.0)).unwrap();
    assert_eq!(
        serde_json::to_string(&p).unwrap(),
        serde_json::to_string(&again).unwrap()
    );
    assert_eq!(serde_json::to_value(&p).unwrap()["change"], "equal");
    let check = p.verify(&a, &a).unwrap();
    assert_eq!(check.ceiling_met, Some(true));
    assert_eq!(check.residual_lu, 0.0);
}

#[test]
fn stereo_uses_one_gain_per_take_and_accepts_a_silent_tail() {
    let stereo = |samples: &[f32]| {
        let mut meter = LoudnessMeter::new(48000, 2).unwrap();
        meter.push_interleaved(samples).unwrap();
        meter.finish()
    };
    let mut a: Vec<_> = tone(500, 1.0)
        .into_iter()
        .flat_map(|x| [x, -0.5 * x])
        .collect();
    a.resize(6 * 48000 * 2, 0.0);
    let b = render(&a, 0.5);
    let source = stereo(&a);
    assert_eq!(source.momentary_lufs, None);
    assert_eq!(source.short_term_lufs, None);
    let p = plan(&source, &stereo(&b), [25, 1], Some(-9.0)).unwrap();
    let output = render(&a, p.a.gain_linear);
    let (pairs, tail) = output.as_chunks::<2>();
    assert!(tail.is_empty());
    assert!(pairs.iter().all(|[left, right]| *right == -0.5 * left));
    let check = p
        .verify(&stereo(&output), &stereo(&render(&b, p.b.gain_linear)))
        .unwrap();
    assert_eq!(check.ceiling_met, Some(true));
    assert!(check.residual_lu.abs() < 1e-5);
}

#[test]
fn signed_rounding_uses_one_rational_conversion_even_at_huge_offsets() {
    let mut a = measure(&tone(400, 0.5));
    a.frames = (1 << 56) + 1;
    a.max_short_term_lufs = a.max_momentary_lufs;
    a.short_term_lufs = a.momentary_lufs;
    a.range_lu = Some(0.0);
    let mut b = a.clone();
    for (diff, nearest) in [(1, 0), (1000, 0), (1001, 1), (2002, 1), (3003, 2)] {
        b.frames = a.frames + diff;
        let forward = plan(&a, &b, [24000, 1001], None).unwrap();
        let backward = plan(&b, &a, [24000, 1001], None).unwrap();
        assert_eq!(forward.delta_samples, diff as i64);
        assert_eq!(forward.delta_video_frames, nearest);
        assert_eq!(backward.delta_video_frames, -nearest);
        assert_eq!(forward.change, Longer);
        assert_eq!(backward.change, Shorter);
    }
    b.frames = u64::MAX;
    assert_eq!(plan(&a, &b, [24, 1], None), Err(DurationOverflow));
    b.frames = a.frames + (1 << 60);
    assert_eq!(plan(&a, &b, [u32::MAX, 1], None), Err(DurationOverflow));
}

#[test]
fn true_peak_controls_shared_attenuation_even_if_sample_peaks_are_safe() {
    let n = 48000;
    let original: Vec<_> = (0..n)
        .map(|i| {
            let envelope = (i.min(n - i - 1) as f64 / 256.0).min(1.0);
            (1.1 * envelope * (TAU * (i as f64 + 0.5) / 4.0).sin()) as f32
        })
        .collect();
    let alternative = render(&original, 0.9);
    let a = measure(&original);
    let b = measure(&alternative);
    assert!(a.sample_peak_dbfs.unwrap() < -1.0 && b.sample_peak_dbfs.unwrap() < -1.0);
    let unbounded = plan(&a, &b, [60, 1], None).unwrap();
    let limited = plan(&a, &b, [60, 1], Some(-1.0)).unwrap();
    assert!(limited.common_gain_db < -0.8 && limited.common_gain_db > -1.0);
    assert!(limited.a.gain_linear < limited.b.gain_linear && limited.b.gain_linear < 1.0);
    for (old, new) in [(unbounded.a, limited.a), (unbounded.b, limited.b)] {
        assert!((new.gain_db - old.gain_db - limited.common_gain_db).abs() < 1e-12);
    }
    let after_a = measure(&render(&original, limited.a.gain_linear));
    let after_b = measure(&render(&alternative, limited.b.gain_linear));
    let check = limited.verify(&after_a, &after_b).unwrap();
    assert_eq!(check.ceiling_met, Some(true));
    assert!(check.residual_lu.abs() < 1e-5);
    assert!(check.a.headroom_db.unwrap() >= 0.0);
    assert!(check.b.headroom_db.unwrap() >= 0.0);
    let unchecked = limited.verify(&a, &b).unwrap();
    assert_eq!(unchecked.ceiling_met, Some(false));
    assert!(unchecked.a.headroom_db.unwrap() < 0.0);
}

#[test]
fn changed_absolute_gate_is_reported_without_reapplying_gain() {
    let original = tone(4000, 0.0006);
    let mut alternative = tone(2000, 0.5);
    alternative.extend(tone(2000, 0.2));
    let a = measure(&original);
    let b = measure(&alternative);
    let p = plan(&a, &b, [60, 1], None).unwrap();
    assert_eq!(p.a.gain_linear, 1.0);
    let after_b = measure(&render(&alternative, p.b.gain_linear));
    let check = p.verify(&a, &after_b).unwrap();
    assert!(after_b.momentary_lufs.unwrap() < -70.0);
    assert_eq!(check.a.target_error_lu, 0.0);
    assert!(check.residual_lu > 1.0 && check.residual_lu < 3.0);
    assert_eq!(check.b.target_error_lu, check.residual_lu);
    assert_eq!(p, plan(&a, &b, [60, 1], None).unwrap());
}

#[test]
fn unavailable_when_too_short_quiet_or_incomplete() {
    let a = measure(&tone(400, 0.25));
    let no_plan = |b| plan(&a, &b, [60, 1], None);
    assert_eq!(no_plan(measure(&tone(399, 0.25))), Err(TooShort(B)));
    for amp in [0.0, 0.00001] {
        assert_eq!(no_plan(measure(&tone(400, amp))), Err(TooQuiet(B)));
    }
    let mut b = a.clone();
    b.integrated_lufs = None;
    assert_eq!(no_plan(b), Err(IncompleteReport(B)));
    let mut b = a.clone();
    b.true_peak_dbtp = None;
    assert_eq!(no_plan(b), Err(IncompleteReport(B)));
    let mut b = a.clone();
    b.sample_peak_dbfs = None;
    assert_eq!(no_plan(b), Err(IncompleteReport(B)));
    assert_eq!(plan(&a, &a, [60, 1], Some(-100.0)), Err(TargetBelowGate));
}

#[test]
fn invalid_formats_metadata_and_render_changes_are_rejected() {
    let a = measure(&tone(500, 0.1));
    let p = plan(&a, &a, [60, 1], None).unwrap();
    for ratio in [[0, 1], [1, 0]] {
        assert_eq!(plan(&a, &a, ratio, None), Err(InvalidFrameRate));
    }
    for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        assert_eq!(plan(&a, &a, [60, 1], Some(bad)), Err(InvalidCeiling));
        let mut b = a.clone();
        b.range_lu = Some(bad);
        assert_eq!(plan(&a, &b, [60, 1], None), Err(InvalidReport(B)));
        let mut b = a.clone();
        b.true_peak_dbtp = Some(bad);
        assert_eq!(p.verify(&b, &a), Err(InvalidReport(A)));
    }
    let mut b = a.clone();
    b.channels = 2;
    assert_eq!(plan(&a, &b, [60, 1], None), Err(DifferentChannelCounts));
    b.channels = 1;
    b.rate = 44100;
    assert_eq!(plan(&a, &b, [60, 1], None), Err(DifferentRates));
    assert_eq!(p.verify(&a, &b), Err(RenderFormatChanged(B)));
    b.rate = a.rate;
    b.frames -= 1;
    assert_eq!(p.verify(&b, &a), Err(RenderLengthChanged(A)));
    b.frames = a.frames;
    b.true_peak_dbtp = Some(-40.0);
    assert_eq!(plan(&b, &a, [60, 1], None), Err(InvalidReport(A)));
    assert_eq!(p.verify(&a, &measure(&tone(500, 0.0))), Err(TooQuiet(B)));
}
