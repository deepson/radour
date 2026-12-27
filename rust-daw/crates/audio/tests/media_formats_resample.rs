// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::wave::resample::{Quality, Resampler, output_frames};
use std::f64::consts::TAU;
use std::io::{self, ErrorKind};

#[path = "support/realtime.rs"]
mod realtime;

fn convert(
    src: u32,
    dst: u32,
    channels: u16,
    quality: Quality,
    input: &[f32],
    blocks: &[usize],
) -> Vec<f32> {
    let ch = usize::from(channels);
    let count = output_frames((input.len() / ch) as u64, src, dst).unwrap();
    let mut resampler = Resampler::new(src, dst, channels, quality).unwrap();
    let mut output = Vec::with_capacity(count as usize * ch);
    let mut save = |samples: &[f32]| {
        assert_eq!(samples.len() % ch, 0);
        assert!((1..=1024).contains(&(samples.len() / ch)));
        output.extend_from_slice(samples);
        Ok(())
    };
    let ops = realtime::measure(|| {
        let mut offset = 0;
        for &block in blocks.iter().cycle() {
            if offset == input.len() {
                break;
            }
            let end = (offset + block * ch).min(input.len());
            resampler.process(&input[offset..end], &mut save).unwrap();
            offset = end;
        }
    });
    assert_eq!(ops, 0);
    // finish consumes the converter and releases its prepared buffers.
    let total = resampler.finish(save).unwrap();
    assert_eq!(total, count);
    assert_eq!(output.len(), count as usize * ch);
    output
}

fn assert_bits_equal(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(a.to_bits(), b.to_bits(), "index {i}: {a:?} vs {b:?}");
    }
}

fn noise(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| (i as i32).wrapping_mul(0x6517_3a2f).rotate_left(7) as f32 / 1_234_567_890.)
        .collect()
}

#[test]
fn same_rate_is_a_bit_preserving_bypass() {
    let mut signal = noise(64 * 4097);
    signal[..8].copy_from_slice(&[
        -0.,
        0.,
        1.5,
        -2.75,
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        f32::MIN,
        f32::MAX,
    ]);
    for quality in [Quality::Standard, Quality::High] {
        assert_bits_equal(
            &convert(48000, 48000, 64, quality, &signal, &[1, 0, 2, 43, 4096]),
            &signal,
        );
    }
}

#[test]
fn exact_duration_without_float_rounding_or_wraparound() {
    assert_eq!(output_frames(0, 44100, 48000).unwrap(), 0);
    assert_eq!(output_frames(1, 96000, 48000).unwrap(), 1);
    assert_eq!(output_frames(1, 192000, 48000).unwrap(), 0);
    assert_eq!(output_frames(3, 48000, 24000).unwrap(), 2);
    assert_eq!(
        output_frames(48000 * 3600 * 24, 48000, 44100).unwrap(),
        44100 * 3600 * 24
    );
    assert_eq!(output_frames(u64::MAX, 384000, 384000).unwrap(), u64::MAX);
    assert_eq!(output_frames(u64::MAX, 96000, 48000).unwrap(), 1u64 << 63);
    assert!(output_frames(u64::MAX, 44100, 48000).is_err());
    for (src, dst) in [(0, 44100), (44100, 0), (7999, 48000), (48000, 384001)] {
        assert!(output_frames(0, src, dst).is_err());
        assert!(Resampler::new(src, dst, 1, Quality::High).is_err());
    }
    for ch in [0, 65, u16::MAX] {
        assert!(Resampler::new(44100, 48000, ch, Quality::High).is_err());
    }
}

#[test]
fn all_channels_and_each_bit_are_independent_of_chunk_boundaries() {
    let input = noise(6 * 4271);
    for quality in [Quality::Standard, Quality::High] {
        for (src, dst) in [
            (44100, 48000),
            (48000, 44100),
            (96000, 48000),
            (48000, 96000),
            (47999, 48001),
        ] {
            let one = convert(src, dst, 6, quality, &input, &[4271]);
            for blocks in [&[1][..], &[0, 2, 127, 2048, 0, 509, 1]] {
                assert_bits_equal(&convert(src, dst, 6, quality, &input, blocks), &one);
            }
            // Independent mono runs must give the same physical channels.
            for ch in [0, 2, 5] {
                let mono: Vec<_> = input[ch..].iter().step_by(6).copied().collect();
                let expected = convert(src, dst, 1, quality, &mono, &[73]);
                let actual: Vec<_> = one[ch..].iter().step_by(6).copied().collect();
                assert_bits_equal(&actual, &expected);
            }
        }
    }
}

#[test]
fn edges_flush_short_sources_exact_blocks_and_extreme_ratios() {
    for (src, dst, n) in [
        (48000, 44100, 0),
        (48000, 44100, 1),
        (44100, 48000, 1),
        (96000, 48000, 3),
        (48000, 96000, 2047),
        (44100, 48000, 2048),
        (44100, 48000, 2049),
        (48000, 44100, 4096),
        (384000, 8000, 1),
        (384000, 8000, 2048),
        (384000, 8000, 15001),
        (8000, 384000, 103),
        (383999, 8000, 123),
    ] {
        let input = vec![0.25; n];
        let output = convert(src, dst, 1, Quality::High, &input, &[7, 1, 9999]);
        let exact = (n as f64 * f64::from(dst) / f64::from(src)).round() as usize;
        assert_eq!(output.len(), exact);
        if !output.is_empty() {
            assert!(output[0] > 0.);
            assert!(*output.last().unwrap() > 0.);
        }
    }
}

#[test]
fn failed_write_incomplete_frame_or_nonfinite_input_poison_the_stream() {
    for input in [&[1., 2., 3.][..], &[1., f32::NAN], &[f32::INFINITY, 1.]] {
        let mut src = Resampler::new(44100, 48000, 2, Quality::High).unwrap();
        assert!(src.process(input, |_| panic!()).is_err());
        assert!(src.process(&[], |_| panic!()).is_err());
        assert!(src.finish(|_| panic!()).is_err());
    }
    let reject = |_: &[f32]| -> io::Result<()> { Err(ErrorKind::StorageFull.into()) };
    let mut converter = Resampler::new(48000, 96000, 2, Quality::Standard).unwrap();
    assert_eq!(
        converter.process(&[0.; 4096], reject).unwrap_err().kind(),
        ErrorKind::StorageFull
    );
    assert_eq!(
        converter.finish(|_| Ok(())).unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    let mut converter = Resampler::new(48000, 96000, 2, Quality::High).unwrap();
    converter.process(&[1., 2.], |_| panic!()).unwrap();
    assert_eq!(
        converter.finish(reject).unwrap_err().kind(),
        ErrorKind::StorageFull
    );
    let mut converter = Resampler::new(48000, 96000, 1, Quality::High).unwrap();
    converter
        .process(&[f32::MAX, f32::MAX], |_| panic!())
        .unwrap();
    assert_eq!(
        converter.finish(|_| Ok(())).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

fn tone(n: usize, rate: u32, hz: f64) -> Vec<f32> {
    (0..n)
        .map(|i| (TAU * hz * i as f64 / f64::from(rate) + 0.31).sin() as f32)
        .collect()
}

fn rms(values: impl Iterator<Item = f64>, count: usize) -> f64 {
    (values.map(|x| x * x).sum::<f64>() / count as f64).sqrt()
}

#[test]
fn impulses_have_no_fixed_latency_or_channel_bleed() {
    for (src, dst) in [
        (44100, 48000),
        (48000, 44100),
        (96000, 48000),
        (48000, 96000),
    ] {
        let mut input = vec![0.; 8192 * 2];
        let position = src as usize / 20;
        input[2 * position + 1] = 1.;
        let out = convert(src, dst, 2, Quality::High, &input, &[73, 2035]);
        assert!(out.iter().step_by(2).all(|s| *s == 0.));
        let active: Vec<_> = out[1..].iter().step_by(2).copied().collect();
        let peak = active
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap()
            .0;
        assert_eq!(peak, dst as usize / 20);
        for i in 1..=300 {
            assert!((active[peak - i] - active[peak + i]).abs() < 1e-7);
        }
        let area = active.iter().map(|&x| f64::from(x)).sum::<f64>();
        assert!((area - f64::from(dst) / f64::from(src)).abs() < 1e-5);
    }
}

// Fit sine and cosine jointly, so a non-integral number of cycles cannot
// bias the gain or phase measurement. Ignore only the FIR edge transients.
fn response(output: &[f32], rate: u32, hz: f64) -> (f64, f64, f64) {
    let edge = 512;
    let ideal = tone(output.len(), rate, hz);
    let mut ss = 0.;
    let mut cc = 0.;
    let mut sc = 0.;
    let mut ys = 0.;
    let mut yc = 0.;
    for (i, &sample) in output
        .iter()
        .enumerate()
        .take(output.len() - edge)
        .skip(edge)
    {
        let (s, c) = (TAU * hz * i as f64 / f64::from(rate) + 0.31).sin_cos();
        let y = f64::from(sample);
        ss += s * s;
        cc += c * c;
        sc += s * c;
        ys += s * y;
        yc += c * y;
    }
    let determinant = ss * cc - sc * sc;
    let a = (cc * ys - sc * yc) / determinant;
    let b = (ss * yc - sc * ys) / determinant;
    let error = rms(
        (edge..output.len() - edge).map(|i| f64::from(output[i]) - f64::from(ideal[i])),
        output.len() - 2 * edge,
    );
    (20. * a.hypot(b).log10(), b.atan2(a), error)
}

fn alias_db(output: &[f32]) -> f64 {
    let body = &output[512..output.len() - 512];
    20. * (2.0_f64.sqrt() * rms(body.iter().map(|&s| f64::from(s)), body.len())).log10()
}

#[test]
fn measured_gain_phase_and_alias_rejection() {
    for quality in [Quality::Standard, Quality::High] {
        let mut worst_gain = 0.0_f64;
        let mut worst_phase = 0.0_f64;
        let mut worst_error = 0.0_f64;
        let mut worst_alias = f64::NEG_INFINITY;
        for (src, dst) in [
            (44100, 48000),
            (48000, 44100),
            (96000, 48000),
            (48000, 96000),
        ] {
            let nyquist = 0.5 * f64::from(src.min(dst));
            let edge = if quality == Quality::High { 0.92 } else { 0.88 };
            for hz in [20., 997., 0.5 * nyquist, 0.8 * nyquist, edge * nyquist] {
                let input = tone(4096, src, hz);
                let out = convert(src, dst, 1, quality, &input, &[137, 225]);
                let (gain, phase, error) = response(&out, dst, hz);
                worst_gain = worst_gain.max(gain.abs());
                worst_phase = worst_phase.max(phase.abs());
                worst_error = worst_error.max(error);
            }
            if src > dst {
                for fraction in [0.001, 0.37, 0.91] {
                    let hz = nyquist + 0.5 * f64::from(src - dst) * fraction;
                    let input = tone(4096, src, hz);
                    let out = convert(src, dst, 1, quality, &input, &[1024]);
                    worst_alias = worst_alias.max(alias_db(&out));
                }
            }
        }
        println!(
            "{quality:?}: |gain| {worst_gain:.8} dB, |phase| {worst_phase:.3e} rad, RMS error {worst_error:.3e}, alias {worst_alias:.1} dB"
        );
        match quality {
            Quality::Standard => {
                assert!(worst_gain < 0.002 && worst_phase < 0.0001);
                assert!(worst_error < 0.0002);
                assert!(worst_alias < -75.);
            }
            Quality::High => {
                assert!(worst_gain < 0.00002 && worst_phase < 0.000001);
                assert!(worst_error < 0.000002);
                assert!(worst_alias < -115.);
            }
        }
    }
}

#[test]
fn very_large_coprime_rates_keep_time_and_passband_gain() {
    let input = tone(8192, 47999, 19800.);
    let out = convert(47999, 44101, 1, Quality::High, &input, &[31, 193, 1024]);
    let (gain, phase, error) = response(&out, 44101, 19800.);
    assert!(gain.abs() < 0.00004 && phase.abs() < 0.000001 && error < 0.000003);
}

#[cfg(target_os = "linux")]
fn native(src: u32, dst: u32, input: &[f32]) -> Vec<f32> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("python3")
        .args([
            "-B",
            "tests/media_formats_src_reference.py",
            &src.to_string(),
            &dst.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let bytes: Vec<_> = input.iter().flat_map(|x| x.to_ne_bytes()).collect();
    stdin.write_all(&bytes).unwrap();
    drop(stdin);
    let reference = child.wait_with_output().unwrap();
    assert!(reference.status.success());
    assert_eq!(reference.stdout.len() % 4, 0);
    reference
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_ne_bytes)
        .collect()
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "uses the system libsamplerate.so.0 and Python 3"]
fn compare_high_quality_with_libsamplerate_best_sinc() {
    for (src, dst) in [
        (44100, 48000),
        (48000, 44100),
        (96000, 48000),
        (48000, 96000),
    ] {
        let input = tone(8191, src, 20000.);
        let rust = convert(src, dst, 1, Quality::High, &input, &[128, 500]);
        let reference = native(src, dst, &input);
        let (gain, phase, _) = response(&rust, dst, 20000.);
        let (ngain, nphase, _) = response(&reference, dst, 20000.);
        let n = rust.len().min(reference.len());
        let delta = rms(
            (512..n - 512).map(|i| f64::from(rust[i]) - f64::from(reference[i])),
            n - 1024,
        );
        println!(
            "{src}->{dst} frames Rust {} native {}, 20 kHz gain {gain:.8}/{ngain:.8} dB, phase {phase:.2e}/{nphase:.2e} rad, delta RMS {delta:.3e}",
            rust.len(),
            reference.len()
        );
        assert!(rust.len().abs_diff(reference.len()) <= 1 && delta < 0.00002);
        if src > dst {
            let hz = 0.5 * f64::from(dst) + 0.125 * f64::from(src - dst);
            let stop = tone(8191, src, hz);
            let rust = alias_db(&convert(src, dst, 1, Quality::High, &stop, &[2048]));
            let reference = alias_db(&native(src, dst, &stop));
            println!("{src}->{dst} {hz} Hz alias Rust {rust:.1} native {reference:.1} dB");
            assert!(rust < -115. && reference < -100.);
        }
    }
}
