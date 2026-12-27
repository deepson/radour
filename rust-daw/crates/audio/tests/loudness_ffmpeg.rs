// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional independent comparison. Only synthetic PCM, no devices or sessions.
use daw_lab_audio::loudness::{ChannelRole::*, LoudnessMeter, LoudnessReport};
use std::f64::consts::TAU;
use std::io::{BufWriter, Seek, Write};
use std::process::Command;

fn metadata(rate: u32, layout: &str, data: &[f32], graph: &str) -> String {
    let mut file = tempfile::tempfile().unwrap();
    {
        let mut bytes = BufWriter::new(&mut file);
        for sample in data {
            bytes.write_all(&sample.to_le_bytes()).unwrap();
        }
        bytes.flush().unwrap();
    }
    file.rewind().unwrap();
    let result = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "f32le",
            "-ar",
            &rate.to_string(),
        ])
        .args(["-channel_layout", layout, "-i", "pipe:0", "-af"])
        .arg(format!("{graph},ametadata=mode=print:file=-"))
        .args(["-f", "null", "-"])
        .stdin(file)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn reference(rate: u32, layout: &str, data: &[f32]) -> Vec<(String, f64)> {
    metadata(rate, layout, data, "ebur128=peak=sample+true:metadata=1")
        .lines()
        .filter_map(|line| line.strip_prefix("lavfi.r128.")?.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.parse().unwrap()))
        .collect()
}

fn compare(label: &str, rate: u32, channels: u16, data: Vec<f32>) -> LoudnessReport {
    let (layout, mut meter) = match channels {
        1 => ("mono", LoudnessMeter::new(rate, 1).unwrap()),
        2 => ("stereo", LoudnessMeter::new(rate, 2).unwrap()),
        6 => (
            "5.1",
            LoudnessMeter::with_roles(rate, &[Front, Front, Front, Lfe, Surround, Surround])
                .unwrap(),
        ),
        _ => unreachable!(),
    };
    for block in data.chunks(257 * usize::from(channels)) {
        meter.push_interleaved(block).unwrap();
    }
    let report = meter.finish();
    let readings = reference(rate, layout, &data);
    let last = |key| readings.iter().rev().find(|(k, _)| k == key).unwrap().1;
    let max = |key| {
        readings
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| *v)
            .fold(f64::NEG_INFINITY, f64::max)
    };
    let db = |key| 20.0 * last(key).log10();
    let checks = [
        ("I", report.integrated_lufs, last("I"), 0.02),
        ("M", report.momentary_lufs, last("M"), 0.002),
        ("S", report.short_term_lufs, last("S"), 0.002),
        ("M max", report.max_momentary_lufs, max("M"), 0.002),
        ("S max", report.max_short_term_lufs, max("S"), 0.002),
        ("LRA", report.range_lu, last("LRA"), 0.02),
        ("sample", report.sample_peak_dbfs, db("sample_peak"), 0.02),
        ("true", report.true_peak_dbtp, db("true_peak"), 0.05),
    ];
    println!("{label} {layout} {rate} Hz, {} frames", report.frames);
    let mut passed = true;
    for (name, value, target, tolerance) in checks {
        let actual = value.unwrap();
        let delta = (actual - target).abs();
        println!("  {name:6} Rust {actual:10.5} FFmpeg {target:10.5} delta {delta:.5}");
        passed &= delta <= tolerance;
    }
    assert!(passed, "{label} {layout} {rate}");
    report
}

fn fade(i: usize, n: usize) -> f64 {
    (i.min(n - i - 1) as f64 / 256.0).min(1.0)
}

#[test]
#[ignore = "requires FFmpeg with ebur128, true peak and ametadata"]
fn multi_rate_mono() {
    for rate in [32000, 44100, 48000, 88200, 96000, 192000] {
        let n = 4 * rate as usize;
        let pcm = (0..n)
            .map(|i| {
                let t = TAU * i as f64 / f64::from(rate);
                let x =
                    0.42 * (50.0 * t).sin() + 0.31 * (1600.0 * t).sin() + 0.12 * (8000.0 * t).sin();
                (fade(i, n) * x) as f32
            })
            .collect();
        compare("bands", rate, 1, pcm);
    }
}

#[test]
#[ignore = "requires FFmpeg with ebur128, true peak and ametadata"]
fn intersample_overload_and_negative_polarity() {
    let n = 4 * 48000;
    let pcm = (0..n)
        .map(|i| {
            let x = (TAU * (i as f64 + 0.5) / 4.0).sin();
            (-1.1 * fade(i, n) * x) as f32
        })
        .collect();
    let report = compare("12 kHz", 48000, 1, pcm);
    assert!(report.sample_peak_dbfs.unwrap() < 0.0 && report.true_peak_dbtp.unwrap() > 0.0);
}

#[test]
#[ignore = "requires FFmpeg with ebur128, true peak and ametadata"]
fn surround_with_dominant_lfe() {
    let n = 4 * 48000;
    let pcm = (0..n)
        .flat_map(|i| {
            let t = TAU * i as f64 / 48000.0;
            [
                0.2 * (300.0 * t).sin(),
                0.1 * (500.0 * t).sin(),
                0.15 * (600.0 * t).sin(),
                0.95 * (50.0 * t).sin(),
                0.25 * (900.0 * t).sin(),
                -0.3 * (1000.0 * t).sin(),
            ]
            .map(|v| (v * fade(i, n)) as f32)
        })
        .collect();
    compare("channel roles", 48000, 6, pcm);
}

#[test]
#[ignore = "requires FFmpeg with ebur128, true peak and ametadata"]
fn stereo_steps_before_and_after_master_gain() {
    let rate = 48000;
    let n = 20 * rate;
    let pcm: Vec<_> = (0..n)
        .flat_map(|i| {
            let t = TAU * i as f64 / rate as f64;
            let level = match i / rate {
                0..=4 => 0.8,
                5..=10 => 0.14,
                11..=14 => 0.00001,
                _ => 0.55,
            };
            let gain = fade(i, n) * level;
            [
                (gain * (1000.0 * t).sin()) as f32,
                (0.5 * gain * (400.0 * t).sin()) as f32,
            ]
        })
        .collect();
    let quieter = pcm.iter().map(|x| x * 0.5).collect();
    let a = compare("steps", rate as u32, 2, pcm);
    let b = compare("half gain", rate as u32, 2, quieter);
    let gain_db = 20.0 * 0.5_f64.log10();
    assert!((b.integrated_lufs.unwrap() - a.integrated_lufs.unwrap() - gain_db).abs() < 1e-10);
    assert!((b.true_peak_dbtp.unwrap() - a.true_peak_dbtp.unwrap() - gain_db).abs() < 1e-10);
    assert_eq!(a.range_lu, b.range_lu);
}

#[test]
#[ignore = "requires FFmpeg with ebur128, true peak and ametadata"]
fn audition_gain_is_checked_on_rendered_samples_with_both_meters() {
    use daw_lab_audio::loudness::compare::plan;
    let measure = |pcm: &[f32]| {
        let mut meter = LoudnessMeter::new(48000, 1).unwrap();
        meter.push_interleaved(pcm).unwrap();
        meter.finish()
    };
    let render = |data: &[f32], gain: f64| {
        data.iter()
            .map(|&x| (f64::from(x) * gain) as f32)
            .collect::<Vec<_>>()
    };
    let test = |a: Vec<f32>, b: Vec<f32>, limit| {
        let p = plan(&measure(&a), &measure(&b), [60, 1], limit).unwrap();
        let out_a = render(&a, p.a.gain_linear);
        let out_b = render(&b, p.b.gain_linear);
        let check = p.verify(&measure(&out_a), &measure(&out_b)).unwrap();
        let [left, right] = [&out_a, &out_b].map(|pcm| {
            let values = reference(48000, "mono", pcm);
            let last = |key| values.iter().rev().find(|(k, _)| k == key).unwrap().1;
            // FFmpeg exports linear peaks rounded to 0.001. At very low
            // levels use only its LUFS-I metadata for the gate comparison.
            if let Some(ceiling) = limit {
                let peak = 20.0 * last("true_peak").log10();
                println!("FFmpeg true peak {peak:.6} dBTP");
                assert!(peak.is_finite() && peak <= ceiling && peak > ceiling - 0.01);
            }
            last("I")
        });
        let independent = right - left;
        println!(
            "Residual Rust {:.6} LU, FFmpeg {independent:.6} LU",
            check.residual_lu
        );
        assert!((check.residual_lu - independent).abs() < 0.02);
        check
    };
    let high = |n, amp| {
        (0..n)
            .map(|i| (amp * fade(i, n) * (TAU * (i as f64 + 0.5) / 4.0).sin()) as f32)
            .collect()
    };
    let limited = test(high(48000, 1.1), high(81600, 0.99), Some(-1.0));
    assert_eq!(limited.ceiling_met, Some(true));
    assert!(limited.residual_lu.abs() < 1e-5);

    let tone = |n, amp| {
        (0..n)
            .map(|i| (amp * (TAU * i as f64 / 48.0).sin()) as f32)
            .collect::<Vec<_>>()
    };
    let mut stepped = tone(96000, 0.5);
    stepped.extend(tone(96000, 0.2));
    let gated = test(tone(192000, 0.0006), stepped, None);
    assert!(gated.residual_lu > 1.0);
}

#[test]
#[ignore = "requires FFmpeg with ebur128, asetnsamples, astats and ametadata"]
fn every_profile_window_and_the_short_final_peak() {
    use daw_lab_audio::loudness::profile::LoudnessProfile;
    for rate in [44100, 48000, 96000] {
        let hop = rate as usize / 10;
        let full = 60 * hop;
        let mut data = Vec::with_capacity((full + 17) * 2);
        for i in 0..full + 17 {
            let phase = TAU * i as f64 / f64::from(rate);
            let scale = [0.8, 0.1, 0.004, 0.3, 0.015][(i / hop) % 5];
            data.push((scale * (991.0 * phase).sin()) as f32);
            data.push((-0.9 * scale * (2077.0 * phase).cos()) as f32);
        }
        data[4 * hop] = -1.05;
        *data.last_mut().unwrap() = 1.25;
        let mut meter = LoudnessProfile::new(rate, 2, 900).unwrap();
        let mut points = Vec::new();
        for block in data.chunks(257 * 2) {
            meter
                .push_interleaved(block, |point| points.push(point))
                .unwrap();
        }
        let total = meter.finish(|point| points.push(point));
        assert_eq!(total.points, 61);
        assert_eq!(total.full_scale_samples, 2);
        assert_eq!(total.peak_frame, Some(900 + full as u64 + 16));
        assert_eq!(total.peak_channel, Some(1));
        assert_eq!(points[60].end - points[60].start, 17);
        assert!(points[60].partial);
        assert_eq!(points[60].momentary_lufs, None);
        assert_eq!(points[60].short_term_lufs, None);

        let readings = reference(rate, "stereo", &data[..full * 2]);
        let mut max_lu = 0.0_f64;
        for (key, width) in [("M", 4), ("S", 30)] {
            let expected = readings.iter().filter(|(k, _)| k == key);
            assert_eq!(expected.clone().count(), 60);
            for (i, (point, (_, value))) in points.iter().zip(expected).enumerate() {
                let actual = if key == "M" {
                    point.momentary_lufs
                } else {
                    point.short_term_lufs
                };
                if i + 1 < width {
                    assert_eq!(actual, None);
                } else {
                    max_lu = max_lu.max((actual.unwrap() - value).abs());
                }
            }
        }

        // ebur128 reports a running peak. Use astats reset per interval to
        // get independent sample peaks, preserving the unpadded 17-frame tail.
        let graph = format!(
            "asetnsamples=n={hop}:p=0,astats=metadata=1:reset=1:measure_perchannel=none:measure_overall=Peak_level"
        );
        let peaks = metadata(rate, "stereo", &data, &graph);
        let peaks: Vec<f64> = peaks
            .lines()
            .filter_map(|line| line.strip_prefix("lavfi.astats.Overall.Peak_level="))
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(peaks.len(), points.len());
        let max_db = points
            .iter()
            .zip(peaks)
            .map(|(p, peak)| (p.sample_peak_dbfs.unwrap() - peak).abs())
            .fold(0.0_f64, f64::max);
        println!(
            "Profile at {rate} Hz, 57 M + 31 S windows and 61 peaks. Max error {max_lu:.8} LU, {max_db:.8} dB"
        );
        assert!(max_lu <= 0.002 && max_db <= 0.000002);
    }
}

#[test]
#[ignore = "requires FFmpeg with ebur128, true peak and ametadata"]
fn float_wav_normalization_is_checked_after_reopening_the_export() {
    use daw_lab_audio::loudness::normalize::{Outcome::*, plan};
    use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

    let rate = 48000;
    let measure = |pcm: &[f32]| {
        let mut meter = LoudnessMeter::new(rate, 1).unwrap();
        for block in pcm.chunks(257) {
            meter.push_interleaved(block).unwrap();
        }
        meter
    };
    let check = |label, pcm: Vec<f32>, target, ceiling, outcome| {
        let p = plan(measure(&pcm), target, ceiling).unwrap();
        let mut file = tempfile::tempfile().unwrap();
        let spec = WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let mut w = WavWriter::new(BufWriter::new(&mut file), spec).unwrap();
        for original in pcm.chunks(4096) {
            let mut chunk = original.to_vec();
            p.apply(&mut chunk).unwrap();
            for sample in chunk {
                w.write_sample(sample).unwrap();
            }
        }
        w.finalize().unwrap();
        file.rewind().unwrap();
        let mut reader = WavReader::new(std::io::BufReader::new(file)).unwrap();
        assert_eq!(reader.spec(), spec);
        let output: Vec<_> = reader.samples::<f32>().collect::<Result<_, _>>().unwrap();
        assert_eq!(output.len(), pcm.len());
        let after = measure(&output).finish();
        let v = p.verify(&after).unwrap();
        assert_eq!(v.outcome, outcome);
        assert!(v.headroom_db >= 0.0);
        let actual = after.integrated_lufs.unwrap();
        let values = reference(rate, "mono", &output);
        let last = |key| values.iter().rev().find(|(k, _)| k == key).unwrap().1;
        let independent = last("I");
        println!(
            "{label}, gain {:.7} dB, LUFS-I Rust {actual:.7}, FFmpeg {independent:.7}",
            p.gain_db
        );
        assert!((actual - independent).abs() <= 0.02);
        // FFmpeg exports peaks as linear amplitudes rounded to 0.001.
        // Compare amplitudes directly, even near the absolute loudness gate.
        for (reference_name, db) in [
            ("sample_peak", after.sample_peak_dbfs.unwrap()),
            ("true_peak", after.true_peak_dbtp.unwrap()),
        ] {
            let amplitude = 10.0_f64.powf(db / 20.0);
            let other = last(reference_name);
            println!("{reference_name} Rust {amplitude:.7}, FFmpeg {other:.7}");
            assert!((amplitude - other).abs() <= 0.001);
            assert!(other <= 10.0_f64.powf(ceiling / 20.0) + 0.0005);
        }
    };
    let tone = |amp: f64| {
        (0..192000)
            .map(|i| {
                let scale = if i < 96000 { amp } else { 0.4 * amp };
                (scale * (TAU * i as f64 / 48.0).sin()) as f32
            })
            .collect::<Vec<_>>()
    };
    check(
        "attenuation across gate",
        tone(0.5),
        -67.44,
        -1.0,
        TargetMet,
    );
    check("boost across gate", tone(0.0007), -23.0, -1.0, TargetMet);
    let hi = (0..192000)
        .map(|i| (1.1 * fade(i, 192000) * (TAU * (i as f64 + 0.5) / 4.0).sin()) as f32)
        .collect();
    check("intersample peak", hi, 0.0, -1.0, PeakLimited);
}
