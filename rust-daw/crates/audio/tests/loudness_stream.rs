// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Continuous gaps, independent ranges, clock and FIR boundaries.
#[path = "support/realtime.rs"]
mod realtime;

use daw_lab_audio::loudness::{
    ChannelRole::{Front, Lfe, Surround},
    LoudnessError::{BlockShape, FrameOverflow, HistoryFull, NonFiniteSample},
    LoudnessMeter, LoudnessReport, normalize,
};
use std::f64::consts::PI;

fn exact(actual: LoudnessReport, expected: LoudnessReport) {
    assert_eq!(actual, expected);
    let bits = |r: LoudnessReport| {
        [
            r.integrated_lufs,
            r.momentary_lufs,
            r.short_term_lufs,
            r.max_momentary_lufs,
            r.max_short_term_lufs,
            r.range_lu,
            r.sample_peak_dbfs,
            r.true_peak_dbtp,
        ]
        .map(|v| v.map(f64::to_bits))
    };
    assert_eq!(bits(actual), bits(expected));
}

fn mono(rate: u32, samples: &[f32]) -> LoudnessReport {
    let mut m = LoudnessMeter::new(rate, 1).unwrap();
    m.push_interleaved(samples).unwrap();
    m.finish()
}

// Direct convolution with analytic Blackman-windowed sinc phases. No ring,
// cursor, per-block padding or reuse of the production polyphase table.
fn direct_peak(data: &[f32]) -> f64 {
    let mut peak = data.iter().map(|x| f64::from(x.abs())).fold(0., f64::max);
    for fraction in [0.25, 0.5, 0.75] {
        let taps: [f64; 64] = std::array::from_fn(|i| {
            let angle = PI * (i as f64 - 31.0 - fraction);
            let window = 0.42 + 0.5 * (angle / 32.0).cos() + 0.08 * (angle / 16.0).cos();
            window * angle.sin() / angle
        });
        let norm: f64 = taps.iter().sum();
        for start in -63..data.len() as isize {
            let sum: f64 = taps
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let x = data
                        .get((start + i as isize) as usize)
                        .copied()
                        .unwrap_or(0.0);
                    h * f64::from(x)
                })
                .sum();
            peak = peak.max((sum / norm).abs());
        }
    }
    20.0 * peak.log10()
}

#[test]
fn short_gaps_and_range_ends_match_full_convolution() {
    let mut m = LoudnessMeter::new(48000, 1).unwrap();
    for gap in 0..=66 {
        for (prefix, suffix) in [
            (&[0.75, -0.75, 0.75][..], &[0.75, -0.75][..]),
            (&[-0.8][..], &[-0.8][..]),
            (&[0.65, 0.65][..], &[-0.8, -0.8][..]),
        ] {
            let mut input = prefix.to_vec();
            input.resize(input.len() + gap, 0.);
            input.extend(suffix);
            let reference = direct_peak(&input);
            m.push_interleaved(prefix).unwrap();
            m.push_silence(gap as u64).unwrap();
            for x in suffix.chunks(1) {
                m.push_planar(&[x]).unwrap();
            }
            let r = m.finish_and_reset();
            assert_eq!(r.frames, input.len() as u64);
            assert!(r.integrated_lufs.is_none());
            assert!((r.true_peak_dbtp.unwrap() - reference).abs() < 1e-12);
            exact(r, mono(48000, &input));
        }
    }
}

#[test]
fn sparse_programmes_match_real_pcm_across_every_clock_phase() {
    for rate in [
        8000, 8001, 11025, 44100, 47999, 48000, 96000, 192000, 384000,
    ] {
        // A nonzero at both ends forces the sample-by-sample reference
        // down the normal PCM path, including every silent frame.
        let mut data = vec![0.0; rate as usize * 7 + 37];
        data[..3].copy_from_slice(&[-0.32, 0.6, 0.6]);
        for tick in 1..=10 {
            let end = ((rate * tick + 5) / 10) as usize;
            data[end - 1..end + 2].copy_from_slice(&[0.23, -0.19, 0.15]);
        }
        let last = data.len() - 1;
        data[last - 10..=last].fill(-0.9);
        let reference = mono(rate, &data);
        assert!(reference.integrated_lufs.is_some());
        assert!(reference.range_lu.is_some());
        let mut m = LoudnessMeter::new(rate, 1).unwrap();
        for limited in [false, true] {
            if limited {
                m = m.with_frame_limit(data.len() as u64).unwrap();
            }
            for interval in [false, true] {
                let mut start = 0;
                for (i, &x) in data.iter().enumerate() {
                    if x == 0.0 {
                        continue;
                    }
                    if interval {
                        m.push_silence((i - start) as u64).unwrap();
                    } else {
                        for block in data[start..i].chunks(4096) {
                            m.push_planar(&[block]).unwrap();
                        }
                    }
                    m.push_interleaved(&[x]).unwrap();
                    start = i + 1;
                }
                exact(m.finish_and_reset(), reference.clone());
            }
        }
    }
}

#[test]
fn no_cross_range_leakage_after_restart_or_aborted_input() {
    let roles = [Lfe, Surround, Front];
    let new = || LoudnessMeter::with_roles(11025, &roles).unwrap();
    let mut meter = new();
    let mut previous = vec![0.; 33074];
    previous[0] = 0.25;
    previous[33072..].fill(-1.0);
    let mut empty = new();
    empty.push_silence(48113).unwrap();
    let silence = empty.finish();
    for complete in [true, false] {
        meter
            .push_planar(&[&previous, &previous, &previous])
            .unwrap();
        if complete {
            let report = meter.finish_and_reset();
            assert!(report.integrated_lufs.is_some());
            assert!(report.true_peak_dbtp.unwrap() > 2.0);
        } else {
            meter.reset();
        }
        meter.push_silence(48113).unwrap();
        exact(meter.finish_and_reset(), silence.clone());
        meter.push_interleaved(&[0.8, 0., 0.]).unwrap();
        meter.push_silence(1).unwrap();
        meter.push_interleaved(&[0.8, 0., 0.]).unwrap();
        meter.push_silence(35000).unwrap();
        let lfe = meter.finish_and_reset();
        assert_eq!(lfe.integrated_lufs, None);
        assert_eq!(lfe.short_term_lufs, None);
        assert_eq!(
            lfe.true_peak_dbtp,
            mono(11025, &[0.8, 0., 0.8]).true_peak_dbtp
        );
        let mut fresh = new();
        for m in [&mut fresh, &mut meter] {
            m.push_interleaved(&[0.0, -0.18, 0.07]).unwrap();
            m.push_silence(37001).unwrap();
        }
        exact(meter.finish_and_reset(), fresh.finish());
        exact(meter.finish_and_reset(), new().finish());
    }
}

#[test]
fn huge_gaps_retain_phase_and_check_absolute_positions_without_wrap() {
    let rate = 11025;
    let mut meter = LoudnessMeter::new(rate, 2).unwrap();
    let mut short = LoudnessMeter::new(rate, 2).unwrap();
    let gap = u64::MAX - 2;
    let compact = u64::from(rate) * 5 + gap % u64::from(rate);
    for (m, n) in [(&mut meter, gap), (&mut short, compact)] {
        m.push_interleaved(&[0.23, -0.5]).unwrap();
        m.push_silence(n).unwrap();
    }
    assert_eq!(
        meter.push_planar(&[&[0.0], &[f32::NAN]]),
        Err(NonFiniteSample {
            frame: u64::MAX - 1,
            channel: 1
        })
    );
    assert_eq!(meter.push_silence(2), Err(FrameOverflow));
    for m in [&mut meter, &mut short] {
        m.push_interleaved(&[1., -0.2]).unwrap();
    }
    assert_eq!(meter.push_interleaved(&[1., 1.]), Err(FrameOverflow));
    assert_eq!(meter.push_planar(&[&[0.], &[0.]]), Err(FrameOverflow));
    meter.push_silence(0).unwrap();
    let mut expected = short.finish();
    expected.frames = u64::MAX;
    exact(meter.finish_and_reset(), expected);
    meter.push_silence(u64::MAX).unwrap();
    let silent = meter.finish();
    assert_eq!(silent.frames, u64::MAX);
    assert_eq!(silent.true_peak_dbtp, None);
}

#[test]
fn an_impulse_on_the_last_frame_of_a_hop_after_a_very_long_gap() {
    // All ten fractional phases. Skipping a whole number of seconds must
    // preserve the exact start of the final 400 ms and 3 s windows, even
    // beyond the range of exactly representable f64 integer frame indices.
    for rate in [8001, 11025, 47999] {
        let skip = (1_u64 << 41) * u64::from(rate);
        for tick in 60..70 {
            let at = ((rate * tick + 5) / 10) as usize;
            let mut reference = vec![0.0; at];
            reference[at - 1] = -0.75;
            let mut r = mono(rate, &reference);
            assert!(r.momentary_lufs.is_some() && r.short_term_lufs.is_some());
            r.frames += skip;
            let mut meter = LoudnessMeter::new(rate, 1).unwrap();
            meter.push_silence(r.frames - 1).unwrap();
            meter.push_interleaved(&[-0.75]).unwrap();
            exact(meter.finish(), r);
        }
    }
}

#[test]
fn fixed_budget_and_failed_block_never_change_a_partial_range() {
    let frames = 4410;
    let mut meter = LoudnessMeter::new(11025, 2)
        .unwrap()
        .with_frame_limit(frames)
        .unwrap();
    meter.push_interleaved(&[-0.8, -0.6]).unwrap();
    meter.push_silence(frames - 2).unwrap();
    assert_eq!(meter.push_interleaved(&[1.]), Err(BlockShape));
    assert_eq!(meter.push_silence(2), Err(HistoryFull));
    assert_eq!(meter.push_interleaved(&[1., 1., 1., 1.]), Err(HistoryFull));
    assert_eq!(meter.push_planar(&[&[0.; 2], &[0.; 2]]), Err(HistoryFull));
    meter.push_planar(&[&[0.1], &[0.1]]).unwrap();
    let mut expected = LoudnessMeter::new(11025, 2).unwrap();
    let mut data = vec![0.; frames as usize * 2];
    data[..2].copy_from_slice(&[-0.8, -0.6]);
    data[2 * frames as usize - 2..].fill(0.1);
    expected.push_interleaved(&data).unwrap();
    exact(meter.finish_and_reset(), expected.finish());
    meter.push_silence(frames).unwrap();
    assert_eq!(meter.push_silence(1), Err(HistoryFull));
    assert!(matches!(
        meter.with_frame_limit(frames - 1),
        Err(HistoryFull)
    ));
}

#[test]
fn short_clip_silence_and_preallocated_ranges_have_no_heap_activity() {
    let mut fresh = LoudnessMeter::new(44100, 1).unwrap();
    let short = [0.4; 11];
    let operations = realtime::measure(|| {
        fresh.push_interleaved(&short).unwrap();
        fresh.finish_and_reset();
        fresh.push_silence(3600 * 44100).unwrap();
        fresh.push_interleaved(&[-0.; 17]).unwrap();
        fresh.finish_and_reset();
    });
    assert_eq!(operations, 0);
    // Exact 100 ms boundary at a fractional rate, with both histories
    // populated to their maximum. Check repeated finalization and reset.
    let rate = 8003;
    let frames = ((rate * 43 + 5) / 10) as usize;
    let mut meter = LoudnessMeter::new(rate, 2)
        .unwrap()
        .with_frame_limit(frames as u64)
        .unwrap();
    let pcm: Vec<_> = (0..frames)
        .map(|i| if i % 2 == 0 { 0.25 } else { -0.25 })
        .collect();
    let operations = realtime::measure(|| {
        for _ in 0..2 {
            for block in pcm.chunks(127) {
                meter.push_planar(&[block, block]).unwrap();
            }
            assert_eq!(meter.push_silence(1), Err(HistoryFull));
            let report = meter.finish_and_reset();
            assert!(report.integrated_lufs.is_some());
            assert!(report.range_lu.is_some());
            meter.push_interleaved(&[-1., 1.]).unwrap();
            meter.push_silence(frames as u64 - 1).unwrap();
            meter.reset();
        }
    });
    assert_eq!(operations, 0);
}

#[test]
fn gain_planning_keeps_quiet_powers_across_gaps_and_resets() {
    let mut meter = LoudnessMeter::new(8000, 1)
        .unwrap()
        .with_frame_limit(80000)
        .unwrap();
    meter.push_interleaved(&[0.15; 39]).unwrap();
    meter.push_silence(73061).unwrap();
    meter.finish_and_reset();
    let clip = |a: f32| {
        (0..4000)
            .map(|i| if i % 11 < 6 { a } else { -a })
            .collect::<Vec<f32>>()
    };
    let a = clip(0.005);
    let b = clip(0.0001);
    let mut full = a.clone();
    full.resize(72000, 0.0);
    full.extend_from_slice(&b);
    let mut original = LoudnessMeter::new(8000, 1).unwrap();
    original.push_interleaved(&full).unwrap();
    meter.push_interleaved(&a).unwrap();
    meter.push_silence(68000).unwrap();
    meter.push_interleaved(&b).unwrap();
    let expected = normalize::plan(original, -23.0, -1.0).unwrap();
    assert_eq!(normalize::plan(meter, -23.0, -1.0).unwrap(), expected);
}

#[test]
#[ignore = "CPU probe, use an optimized audio crate"]
fn gap_cost_and_daily_history_budget() {
    use std::hint::black_box;
    use std::time::Instant;

    let rate = 48000;
    let frames = 60 * rate as usize;
    let limits = 24 * 3600 * u64::from(rate);
    let mut meter = LoudnessMeter::new(rate, 2)
        .unwrap()
        .with_frame_limit(limits)
        .unwrap();
    // Leading and trailing impulses keep the one-block input on the
    // normal sample-by-sample path. The other paths receive identical PCM.
    let mut data = vec![0.0; frames * 2];
    data[..2].copy_from_slice(&[0.25, -0.5]);
    data[2 * frames - 2..].copy_from_slice(&[-0.37, 0.65]);
    let mut times = [Vec::new(), Vec::new(), Vec::new()];
    let mut reference = None;
    for pass in 0..6 {
        for j in 0..3 {
            let mode = (j + pass) % 3;
            let now = Instant::now();
            let input = black_box(data.as_slice());
            match mode {
                0 => meter.push_interleaved(input).unwrap(),
                1 => {
                    for block in input.chunks(8192) {
                        meter.push_interleaved(block).unwrap();
                    }
                }
                _ => {
                    meter.push_interleaved(&input[..2]).unwrap();
                    meter.push_silence(frames as u64 - 2).unwrap();
                    meter.push_interleaved(&input[2 * frames - 2..]).unwrap();
                }
            }
            let report = meter.finish_and_reset();
            let elapsed = now.elapsed().as_secs_f64() * 1000.0;
            if pass != 0 {
                times[mode].push(elapsed);
            }
            exact(report.clone(), reference.get_or_insert(report).clone());
        }
    }
    let medians = times.map(|mut v| {
        v.sort_unstable_by(f64::total_cmp);
        v[2]
    });
    let operations = realtime::measure(|| {
        meter.push_interleaved(&[0.1, -0.2]).unwrap();
        meter.push_silence(limits - 1).unwrap();
        assert_eq!(meter.finish_and_reset().frames, limits);
    });
    assert_eq!(operations, 0);
    println!(
        "60 s stereo gap, 48 kHz, median ms, normal / 4096-frame blocks / explicit gap {medians:.5?}"
    );
    println!("24 h stereo sparse stream, allocator calls after setup {operations}");
}
