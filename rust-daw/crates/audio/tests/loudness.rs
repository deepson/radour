// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::loudness::{ChannelRole::*, LoudnessError::*, LoudnessMeter, LoudnessReport};
use std::f64::consts::TAU;

fn tone(rate: usize, frames: usize, hz: f64, scale: f64) -> Vec<f32> {
    (0..frames)
        .map(|i| (scale * (TAU * hz * i as f64 / rate as f64).sin()) as f32)
        .collect()
}

fn mono(rate: usize, samples: &[f32]) -> LoudnessReport {
    let mut meter = LoudnessMeter::new(rate as u32, 1).unwrap();
    meter.push_interleaved(samples).unwrap();
    meter.finish()
}

fn close(result: Option<f64>, want: f64, tolerance: f64) {
    let actual = result.unwrap();
    assert!(
        (actual - want).abs() <= tolerance,
        "{actual} differs from {want} by more than {tolerance}"
    );
}

#[test]
fn empty_and_silent_ranges_have_no_levels_or_nan() {
    for n in [0, 1, 3200, 24000, 64000] {
        let report = mono(8000, &vec![0.0; n]);
        assert_eq!(report.frames, n as u64);
        assert_eq!(report.rate, 8000);
        assert_eq!(report.channels, 1);
        let value = serde_json::to_value(&report).unwrap();
        for (key, field) in value.as_object().unwrap() {
            if !matches!(key.as_str(), "rate" | "channels" | "frames") {
                assert!(field.is_null(), "{key}: {field}");
            }
        }
        assert_eq!(report.integrated_lufs, None);
        assert_eq!(report.range_lu, None);
        assert_eq!(report.true_peak_dbtp, None);
    }
}

#[test]
fn finite_f32_extremes_remain_finite_even_above_full_scale() {
    for x in [f32::MAX, f32::from_bits(1)] {
        let block: Vec<f32> = [x, -x].into_iter().cycle().take(3200).collect();
        let report = mono(8000, &block);
        let sample = 20.0 * f64::from(x).log10();
        close(report.sample_peak_dbfs, sample, 1e-12);
        let peak = report.true_peak_dbtp.unwrap();
        assert!(peak.is_finite() && peak >= sample);
        assert!(report.momentary_lufs.unwrap().is_finite());
    }
}

#[test]
fn final_fractional_hop_changes_peaks_but_never_creates_a_gate_block() {
    let mut pcm = tone(48000, 19200, 1000.0, 0.1);
    let full = mono(48000, &pcm);
    pcm.extend([1.0; 4799]);
    let tail = mono(48000, &pcm);
    assert_eq!(tail.frames, 23999);
    assert_eq!(tail.integrated_lufs, full.integrated_lufs);
    assert_eq!(tail.momentary_lufs, full.momentary_lufs);
    assert_eq!(tail.sample_peak_dbfs, Some(0.0));
    assert!(tail.true_peak_dbtp.unwrap() > 0.0);
    pcm.push(1.0);
    assert_ne!(mono(48000, &pcm).momentary_lufs, full.momentary_lufs);
}

#[test]
fn valid_rate_range_and_explicit_roles() {
    for bad in [0, 7999, 384001, u32::MAX] {
        assert!(matches!(LoudnessMeter::new(bad, 2), Err(InvalidRate)));
    }
    for bad in [0, 65, u16::MAX] {
        assert!(matches!(
            LoudnessMeter::new(48000, bad),
            Err(InvalidChannelCount)
        ));
    }
    assert!(matches!(LoudnessMeter::new(48000, 6), Err(RolesRequired)));
    assert!(matches!(
        LoudnessMeter::with_roles(48000, &[]),
        Err(InvalidChannelCount)
    ));
    assert!(matches!(
        LoudnessMeter::with_roles(48000, &[Front; 65]),
        Err(InvalidChannelCount)
    ));
    let mut many = LoudnessMeter::with_roles(384000, &[Front; 64]).unwrap();
    many.push_interleaved(&[1.0; 64]).unwrap();
    assert_eq!(many.finish().sample_peak_dbfs, Some(0.0));
}

#[test]
fn failed_block_never_consumes_even_a_valid_prefix() {
    let mut meter = LoudnessMeter::new(48000, 2).unwrap();
    meter.push_interleaved(&[0.0, -0.5]).unwrap();
    assert_eq!(meter.push_planar(&[]), Err(BlockShape));
    assert_eq!(meter.push_planar(&[&[0.0]]), Err(BlockShape));
    assert_eq!(meter.push_planar(&[&[], &[0.0]]), Err(BlockShape));
    assert_eq!(meter.push_interleaved(&[0.0, 1.0, -1.0]), Err(BlockShape));
    for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        let error = Err(NonFiniteSample {
            frame: 2,
            channel: 1,
        });
        assert_eq!(meter.push_planar(&[&[1.0, 1.0], &[1.0, bad]]), error);
        assert_eq!(meter.push_interleaved(&[1.0, 1.0, 1.0, bad]), error);
    }
    meter.push_interleaved(&[]).unwrap();
    meter.push_planar(&[&[], &[]]).unwrap();
    meter.push_planar(&[&[0.0], &[-0.5]]).unwrap();
    let mut expected = LoudnessMeter::new(48000, 2).unwrap();
    expected.push_interleaved(&[0.0, -0.5, 0.0, -0.5]).unwrap();
    assert_eq!(meter.finish(), expected.finish());
}

#[test]
fn only_complete_windows_count_even_at_fractional_frame_boundaries() {
    let rate = 11025;
    let data = tone(rate, rate * 3, 500.0, 0.25);
    let at = |n| mono(rate, &data[..n]);
    let first = rate * 4 / 10;
    let short = at(first - 1);
    assert_eq!(short.integrated_lufs, None);
    assert_eq!(short.momentary_lufs, None);
    assert!(short.true_peak_dbtp.is_some());
    let full = at(first);
    assert_eq!(full.integrated_lufs, full.momentary_lufs);
    assert!(full.integrated_lufs.is_some());
    let almost = at(rate * 3 - 1);
    assert_eq!(almost.short_term_lufs, None);
    assert_eq!(almost.range_lu, None);
    let complete = at(rate * 3);
    assert!(complete.short_term_lufs.is_some());
    assert_eq!(complete.range_lu, Some(0.0));
}

#[test]
fn channel_power_is_summed_after_weighting_and_lfe_still_counts_for_peaks() {
    let data = tone(48000, 19200, 1000.0, 0.1);
    let inverted: Vec<f32> = data.iter().map(|x| -*x).collect();
    let level = mono(48000, &data).integrated_lufs.unwrap();
    // Reference 1 kHz sine, -20 dBFS sample peak, single channel.
    close(Some(level), -23.004, 0.002);
    let mut stereo = LoudnessMeter::new(48000, 2).unwrap();
    stereo.push_planar(&[&data, &inverted]).unwrap();
    close(
        stereo.finish().integrated_lufs,
        level + 10.0 * 2.0_f64.log10(),
        1e-10,
    );
    let mut surround = LoudnessMeter::with_roles(48000, &[Lfe, Surround, Front]).unwrap();
    let bass = tone(48000, 19200, 50.0, 1.25);
    surround.push_planar(&[&bass, &data, &inverted]).unwrap();
    let report = surround.finish();
    close(
        report.integrated_lufs,
        level + 10.0 * 2.41_f64.log10(),
        1e-10,
    );
    close(report.sample_peak_dbfs, 20.0 * 1.25_f64.log10(), 1e-10);
    assert!(report.true_peak_dbtp >= report.sample_peak_dbfs);
    let mut lfe = LoudnessMeter::with_roles(48000, &[Lfe]).unwrap();
    lfe.push_interleaved(&bass).unwrap();
    let only = lfe.finish();
    assert_eq!(only.sample_peak_dbfs, report.sample_peak_dbfs);
    assert_eq!(only.true_peak_dbtp, report.true_peak_dbtp);
    assert_eq!(only.integrated_lufs, None);
    assert_eq!(only.momentary_lufs, None);
}

#[test]
fn absolute_gate_preserves_quiet_window_and_peak_readings() {
    let low = mono(16000, &tone(16000, 48000, 1000.0, 0.0001));
    assert_eq!(low.integrated_lufs, None);
    assert_eq!(low.range_lu, None);
    assert!(low.short_term_lufs.unwrap() < -70.0);
    assert!(low.momentary_lufs.unwrap() < -70.0);
    close(low.sample_peak_dbfs, -80.0, 1e-6);
}

#[test]
fn chunk_sizes_layouts_and_silent_gaps_do_not_affect_a_single_bit() {
    let rate = 11025;
    let len = 4 * rate + 733;
    let mut left = tone(rate, len, 220.0, 0.6);
    let mut right = tone(rate, len, 4321.0, 0.125);
    left[123..=1325].fill(0.0);
    right[523..=4524].fill(0.0);
    right[len - 2..].fill(-0.95);
    let all: Vec<_> = (0..len).flat_map(|i| [left[i], right[i]]).collect();
    let mut reference = LoudnessMeter::new(rate as u32, 2).unwrap();
    reference.push_interleaved(&all).unwrap();
    let mut mixed = LoudnessMeter::new(rate as u32, 2).unwrap();
    let mut start = 0;
    for (i, n) in [1, 1024, 17, 211, 2, 64, 4096]
        .into_iter()
        .cycle()
        .enumerate()
    {
        let end = (start + n).min(len);
        if i % 2 == 0 {
            mixed.push_interleaved(&all[start * 2..end * 2]).unwrap();
        } else {
            mixed
                .push_planar(&[&left[start..end], &right[start..end]])
                .unwrap();
        }
        if end == len {
            break;
        }
        start = end;
    }
    assert_eq!(mixed.finish(), reference.finish());
}

#[test]
fn tail_and_polarity_are_resolved_without_loudness_padding() {
    for sign in [-1.0, 1.0] {
        let report = mono(48000, &[sign, sign]);
        assert_eq!(report.frames, 2);
        assert_eq!(report.sample_peak_dbfs, Some(0.0));
        // Two adjacent unit samples interpolate to almost 4/pi at midpoint.
        close(report.true_peak_dbtp, 20.0 * (8.0 / TAU).log10(), 0.01);
        assert_eq!(report.integrated_lufs, None);
        let mut padded = vec![0.0; 124];
        padded.extend([sign, sign]);
        padded.resize(320, 0.0);
        assert_eq!(mono(48000, &padded).true_peak_dbtp, report.true_peak_dbtp);
    }
}

#[test]
fn oversampled_quarter_rate_tone_recovers_a_hidden_peak() {
    for rate in [32000, 44100, 48000, 96000, 192000, 384000] {
        let data: Vec<f32> = (0..4096)
            .map(|i| {
                let fade = (i.min(4095 - i) as f64 / 256.0).min(1.0);
                let angle = TAU * (i as f64 + 0.5) / 4.0;
                (1.1 * fade * angle.sin()) as f32
            })
            .collect();
        let report = mono(rate, &data);
        close(
            report.sample_peak_dbfs,
            20.0 * (1.1_f64 / 2.0_f64.sqrt()).log10(),
            1e-5,
        );
        close(report.true_peak_dbtp, 20.0 * 1.1_f64.log10(), 0.005);
    }
}
