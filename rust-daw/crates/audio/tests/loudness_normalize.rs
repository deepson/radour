// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::loudness::{
    ChannelRole::*,
    LoudnessMeter, LoudnessReport,
    normalize::{NormalizationError::*, NormalizationPlan, Outcome::*, Verification, plan},
};
use std::f64::consts::TAU;

const RATE: u32 = 8000;

fn tone(ms: usize, amp: f64) -> Vec<f32> {
    (0..ms * 8)
        .map(|i| (amp * (TAU * i as f64 / 8.0).sin()) as f32)
        .collect()
}

fn stepped(amp: f64) -> Vec<f32> {
    let mut pcm = tone(2000, amp);
    pcm.extend(tone(2000, 0.4 * amp));
    pcm
}

fn meter(samples: &[f32]) -> LoudnessMeter {
    let mut m = LoudnessMeter::new(RATE, 1).unwrap();
    for block in samples.chunks(257) {
        m.push_interleaved(block).unwrap();
    }
    m
}

fn rendered(samples: &[f32], gain: f64) -> LoudnessReport {
    let output: Vec<_> = samples
        .iter()
        .map(|&x| (f64::from(x) * gain) as f32)
        .collect();
    meter(&output).finish()
}

fn normalize(
    samples: &[f32],
    target: f64,
    ceiling: f64,
) -> (NormalizationPlan, LoudnessReport, Verification) {
    let p = plan(meter(samples), target, ceiling).unwrap();
    assert_eq!(p.before, meter(samples).finish());
    let mut output = samples.to_vec();
    for block in output.chunks_mut(113) {
        p.apply(block).unwrap();
    }
    let report = meter(&output).finish();
    assert_eq!(rendered(samples, p.gain_linear), report);
    let status = p.verify(&report).unwrap();
    assert_eq!(report.frames as usize, samples.len());
    assert!(report.true_peak_dbtp.unwrap() <= ceiling);
    assert!((report.integrated_lufs.unwrap() - p.predicted_lufs).abs() < 1e-5);
    assert!((status.headroom_db - ceiling + report.true_peak_dbtp.unwrap()).abs() < 1e-10);
    (p, report, status)
}

#[test]
fn both_directions_of_absolute_gate_changes_are_planned() {
    for (amp, target, sign) in [(0.5, -67.44, -1.0), (0.0007, -23.0, 1.0)] {
        let pcm = stepped(amp);
        let (p, _, verified) = normalize(&pcm, target, -1.0);
        let naive = target - p.before.integrated_lufs.unwrap();
        let actual = rendered(&pcm, 10.0_f64.powf(naive / 20.0));
        let error = actual.integrated_lufs.unwrap() - target;
        println!(
            "target {target} LUFS, naive error {error:.6} LU, planned error {:.8} LU",
            verified.target_error_lu
        );
        assert!(p.gain_db * sign > 0.0);
        assert!(error * sign < -1.0);
        assert!(verified.target_error_lu.abs() < 1e-5);
        assert_eq!(verified.outcome, TargetMet);
    }
}

#[test]
fn best_permitted_loudness_can_occur_before_the_peak_limit() {
    let pcm = stepped(0.5);
    let (p, after, verified) = normalize(&pcm, -55.0, -58.5);
    let limit = p.ceiling_dbtp - p.before.true_peak_dbtp.unwrap();
    let at_limit = rendered(&pcm, 10.0_f64.powf(limit / 20.0));
    let measured = after.integrated_lufs.unwrap();
    let louder_gain = at_limit.integrated_lufs.unwrap();
    println!("Gate limited at {measured:.6} LUFS, versus {louder_gain:.6} at the peak limit");
    assert!(p.gain_db < limit - 0.1);
    assert!(measured > louder_gain + 1.0);
    assert!(verified.target_error_lu < -1.0);
    assert_eq!(verified.outcome, GateLimited);
    assert_eq!(
        serde_json::to_value(verified).unwrap()["outcome"],
        "gate_limited"
    );
}

#[test]
fn one_gain_preserves_stereo_balance_and_sign_with_odd_block_sizes() {
    let rate = 11025;
    let left: Vec<_> = (0..rate * 2 + 17)
        .map(|i| (0.01 * (TAU * 997.0 * f64::from(i) / f64::from(rate)).sin()) as f32)
        .collect();
    let right: Vec<_> = left.iter().map(|&x| -2.0 * x).collect();
    let mut m = LoudnessMeter::new(rate, 2).unwrap();
    m.push_planar(&[&left, &right]).unwrap();
    let p = plan(m, -18.0, -2.0).unwrap();
    let mut pcm: Vec<_> = left
        .iter()
        .zip(&right)
        .flat_map(|(&a, &b)| [a, b])
        .collect();
    for block in pcm.chunks_mut(73) {
        p.apply(block).unwrap();
    }
    let mut m = LoudnessMeter::new(rate, 2).unwrap();
    let (frames, rest) = pcm.as_chunks::<2>();
    assert!(rest.is_empty());
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(frame[0], (f64::from(left[index]) * p.gain_linear) as f32);
        assert_eq!(frame[1], -2.0 * frame[0]);
        m.push_interleaved(frame).unwrap();
    }
    let verified = p.verify(&m.finish()).unwrap();
    assert!(p.gain_db > 0.0);
    assert_eq!(verified.outcome, TargetMet);
    assert!(verified.target_error_lu.abs() < 1e-5);
    let encoded = serde_json::to_value(p).unwrap();
    assert_eq!(encoded["before"]["channels"], 2);
    assert_eq!(encoded["target_lufs"], -18.0);
}

#[test]
fn peak_bound_includes_lfe_and_interpolated_samples() {
    let roles = [Front, Lfe];
    let mut left = tone(1500, 0.1);
    let mut lfe: Vec<_> = (0..left.len())
        .map(|i| {
            let scale = i.min(left.len() - 1 - i).min(256) as f64 / 256.0;
            (1.1 * scale * (TAU * (i as f64 + 0.5) / 4.0).sin()) as f32
        })
        .collect();
    let input = |a: &[f32], b: &[f32]| {
        let mut m = LoudnessMeter::with_roles(RATE, &roles).unwrap();
        m.push_planar(&[a, b]).unwrap();
        m
    };
    let p = plan(input(&left, &lfe), -12.0, -1.0).unwrap();
    assert!(p.before.sample_peak_dbfs.unwrap() < -1.0);
    assert!(p.before.true_peak_dbtp.unwrap() > 0.0);
    assert!(p.gain_db < -1.0);
    p.apply(&mut left).unwrap();
    p.apply(&mut lfe).unwrap();
    let after = input(&left, &lfe).finish();
    let verified = p.verify(&after).unwrap();
    assert!(verified.target_error_lu < -5.0);
    assert!((0.0..0.0002).contains(&verified.headroom_db));
    assert_eq!(verified.outcome, PeakLimited);
}

#[test]
fn float_rounding_and_partial_tail_cannot_hide_a_ceiling_violation() {
    let mut pcm = tone(500, 0.1);
    pcm.extend([0.0; 128]);
    pcm.push(-1.0);
    let ceiling = (1..=30)
        .map(|i| -f64::from(i) / 10.0)
        .find(|db| {
            let x = 10.0_f64.powf(*db / 20.0);
            f64::from(x as f32) > x
        })
        .unwrap();
    let (p, _, verified) = normalize(&pcm, -3.0, ceiling);
    assert_eq!(p.before.true_peak_dbtp, Some(0.0));
    assert_eq!(verified.outcome, PeakLimited);
    assert!((0.0..0.0002).contains(&verified.headroom_db));
    let unsafe_gain = 10.0_f64.powf(ceiling / 20.0);
    let over = rendered(&pcm, unsafe_gain);
    assert!(over.true_peak_dbtp.unwrap() > ceiling);
    assert_eq!(p.verify(&over), Err(PeakExceeded));
}

#[test]
fn exact_unity_is_bit_identical_even_at_the_requested_ceiling() {
    let mut pcm = stepped(0.3);
    pcm.extend([-0.0, f32::from_bits(1)]);
    let before = meter(&pcm).finish();
    let p = plan(
        meter(&pcm),
        before.integrated_lufs.unwrap(),
        before.true_peak_dbtp.unwrap(),
    )
    .unwrap();
    assert_eq!(p.gain_linear, 1.0);
    let original = pcm.clone();
    p.apply(&mut pcm).unwrap();
    assert!(
        original
            .iter()
            .zip(&pcm)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
    let verified = p.verify(&meter(&pcm).finish()).unwrap();
    assert_eq!(verified.target_error_lu, 0.0);
    assert_eq!(verified.headroom_db, 0.0);
    assert_eq!(verified.outcome, TargetMet);
}

#[test]
fn gate_duration_and_invalid_requests_fail_explicitly() {
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -70.0,
        -100.0,
        0.1,
    ] {
        assert_eq!(plan(meter(&[]), bad, -1.0), Err(InvalidTarget));
        assert_eq!(plan(meter(&[]), -18.0, bad), Err(InvalidCeiling));
    }
    assert_eq!(plan(meter(&[]), -23.0, -1.0), Err(TooShort));
    assert_eq!(
        plan(meter(&tone(400, 0.5)[1..]), -23.0, -1.0),
        Err(TooShort)
    );
    assert_eq!(plan(meter(&tone(400, 0.0)), -23.0, -1.0), Err(TooQuiet));
    assert_eq!(plan(meter(&tone(400, 0.00001)), -23.0, -1.0), Err(TooQuiet));
    let mut quiet = tone(400, 0.001);
    quiet.push(1.0);
    assert_eq!(plan(meter(&quiet), -23.0, -50.0), Err(CeilingBelowGate));
    let (_, _, verified) = normalize(&tone(400, 0.1), 0.0, 0.0);
    assert_eq!(verified.outcome, PeakLimited);
    let (_, _, near_gate) = normalize(&tone(400, 0.1), (-70.0_f64).next_up(), 0.0);
    assert_eq!(near_gate.outcome, TargetMet);
}

#[test]
fn rejected_slices_are_unchanged_and_changed_renders_fail_verification() {
    let pcm = tone(1000, 0.001);
    let (p, report, _) = normalize(&pcm, -23.0, -1.0);
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
        let mut block = [0.02, 0.03, bad];
        let saved = block.map(f32::to_bits);
        assert_eq!(p.apply(&mut block), Err(NonFiniteSample));
        assert_eq!(block.map(f32::to_bits), saved);
    }
    let check = |edit: fn(&mut LoudnessReport), err| {
        let mut after = report.clone();
        edit(&mut after);
        assert_eq!(p.verify(&after), Err(err));
    };
    check(|r| r.frames -= 1, RenderLengthChanged);
    check(|r| r.rate += 1, RenderFormatChanged);
    check(|r| r.channels = 2, RenderFormatChanged);
    check(|r| r.true_peak_dbtp = None, InvalidReport);
    check(|r| r.momentary_lufs = Some(f64::NAN), InvalidReport);
    check(|r| r.sample_peak_dbfs = Some(0.0), InvalidReport);
    check(|r| r.true_peak_dbtp = Some(-2.0), UnexpectedPeaks);
    let mut invalid = p.clone();
    invalid.gain_linear = f64::NAN;
    assert_eq!(invalid.apply(&mut [1.0]), Err(InvalidGain));
    assert_eq!(invalid.verify(&report), Err(InvalidGain));
    invalid = p.clone();
    invalid.ceiling_dbtp = f64::NAN;
    assert_eq!(invalid.verify(&report), Err(InvalidCeiling));
    assert_eq!(p.verify(&meter(&pcm).finish()), Err(UnexpectedPeaks));
    assert_eq!(
        p.verify(&meter(&tone(1000, 0.2)).finish()),
        Err(TargetExceeded)
    );
    assert_eq!(
        p.verify(&meter(&tone(1000, 0.0)).finish()),
        Err(OutputBelowGate)
    );
}
