// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Case, LoudnessMeter, LoudnessReport, Wave, check, write_pcm};
use std::io::{Read, Seek};
use std::process::{Command, Stdio};

struct Reference {
    i: f64,
    lra: f64,
    max_m: f64,
    max_s: f64,
    sample: f64,
    tp: f64,
}

// The PCM stream is never stored. Temp file only for a few MB of text metadata,
// so stdout cannot stall an input writer on a long clip.
fn compare(case: Case) -> (LoudnessReport, Reference) {
    let mut metadata = tempfile::tempfile().unwrap();
    let mut command = Command::new("ffmpeg");
    command.args([
        "-nostdin",
        "-loglevel",
        "error",
        "-filter_threads",
        "1",
        "-threads",
        "1",
        "-f",
        if cfg!(target_endian = "little") {
            "f32le"
        } else {
            "f32be"
        },
        "-ar",
        &case.rate.to_string(),
        "-channel_layout",
        if case.channels == 1 { "mono" } else { "stereo" },
        "-i",
        "pipe:0",
        "-af",
        "ebur128=peak=sample+true:metadata=1,ametadata=mode=print:file=-",
        "-f",
        "null",
        "-",
    ]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(metadata.try_clone().unwrap())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut buffer = Vec::new();
    let mut meter = LoudnessMeter::new(case.rate, case.channels).unwrap();
    case.stream(|block| {
        meter.push_interleaved(block).unwrap();
        write_pcm(block, &mut input, &mut buffer);
    });
    drop(input);
    assert!(child.wait().unwrap().success());
    let rust = check(case, meter.finish());
    metadata.rewind().unwrap();
    let mut text = String::new();
    metadata.read_to_string(&mut text).unwrap();
    let values = |key| {
        text.lines().filter_map(move |line| {
            let (k, v) = line.strip_prefix("lavfi.r128.")?.split_once('=')?;
            (k == key).then(|| v.parse::<f64>().unwrap())
        })
    };
    let last = |key| values(key).next_back().unwrap();
    let ff = Reference {
        i: last("I"),
        lra: last("LRA"),
        max_m: values("M").reduce(f64::max).unwrap(),
        max_s: values("S").reduce(f64::max).unwrap(),
        sample: last("sample_peak"),
        tp: last("true_peak"),
    };
    let db = |v: f64| (v > 0.).then(|| 20. * v.log10());
    println!(
        "{case:?}  Rust/FFmpeg  I {:.6?}/{:.3}  LRA {:.5?}/{:.3}  M {:.5?}/{:.3}  S {:.5?}/{:.3}  sample {:.5?}/{:.3?}  TP {:.5?}/{:.3?}",
        rust.integrated_lufs,
        ff.i,
        rust.range_lu,
        ff.lra,
        rust.max_momentary_lufs,
        ff.max_m,
        rust.max_short_term_lufs,
        ff.max_s,
        rust.sample_peak_dbfs,
        db(ff.sample),
        rust.true_peak_dbtp,
        db(ff.tp)
    );
    (rust, ff)
}

fn close(a: Option<f64>, b: f64, tolerance: f64) {
    assert!(
        (a.unwrap() - b).abs() <= tolerance,
        "{a:?} vs {b}, tolerance {tolerance}"
    );
}

#[test]
#[ignore = "requires FFmpeg ebur128 and ametadata"]
fn gate_quantisation_and_fractional_clocks() {
    for level in [
        0.0220, 0.02210, 0.02211, 0.02212, 0.02213, 0.02214, 0.02215, 0.02216, 0.02217, 0.02220,
    ] {
        let case = Case::mono(48000, 9 * 48000, Wave::Relative(level));
        let (rust, ff) = compare(case);
        let (reference, gate, count) = super::gates::integrated(case);
        println!("Direct sum I {reference:.6} gate {gate:.6} count {count}");
        close(rust.integrated_lufs, reference, 1e-7);
        close(rust.max_momentary_lufs, ff.max_m, 0.002);
        if !(0.02212..=0.02213).contains(&level) {
            close(rust.integrated_lufs, ff.i, 0.02);
        }
    }
    for rate in [11025, 47999] {
        let first = super::boundary(rate, 4);
        for frames in [first - 1, first, rate * 4] {
            let (rust, _) = compare(Case::mono(rate, frames, Wave::Tone(0.1)));
            assert_eq!(rust.integrated_lufs.is_some(), frames >= first);
        }
    }
}

#[test]
#[ignore = "requires FFmpeg ebur128 and ametadata"]
fn short_and_gated() {
    for rate in [8000, 44100, 48000, 96000, 384000] {
        let (rust, ff) = compare(Case::mono(rate, rate * 4 / 10, Wave::Tone(0.1)));
        close(rust.max_momentary_lufs, ff.max_m, 0.002);
        close(rust.integrated_lufs, ff.i, 0.02);
    }
    for rate in [44100, 48000, 96000] {
        let first = super::boundary(rate, 4);
        let next = super::boundary(rate, 5);
        for (frames, base) in [
            (first - 1, 0.01),
            (first, 0.01),
            (first + 1, 0.01),
            (next - 1, 0.01),
            (next, 0.01),
            (next - 1, 0.),
            (next, 0.),
        ] {
            let (rust, ff) = compare(Case::mono(rate, frames, Wave::LastStep(base)));
            if frames >= first && (base != 0. || frames == next) {
                close(rust.integrated_lufs, ff.i, 0.02);
            } else {
                assert!(rust.integrated_lufs.is_none() && ff.i <= -70.);
            }
        }
    }
    for level in [0., 0.000444, 0.000450] {
        let (rust, ff) = compare(Case::mono(48000, 192000, Wave::Tone(level)));
        if level > 0.000445 {
            close(rust.integrated_lufs, ff.i, 0.02);
        } else {
            assert!(rust.integrated_lufs.is_none());
        }
    }
    for (frames, wave) in super::range_cases() {
        let (rust, ff) = compare(Case::mono(48000, frames, wave));
        if rust.integrated_lufs.is_some() {
            close(rust.integrated_lufs, ff.i, 0.02);
        }
        if frames >= 144000 {
            close(rust.max_short_term_lufs, ff.max_s, 0.002);
        }
        match (frames, rust.range_lu) {
            (144000, _) => assert_eq!(rust.range_lu, Some(0.)),
            (_, Some(_)) => close(rust.range_lu, ff.lra, 0.02),
            (_, None) => assert!(frames < 144000 || rust.integrated_lufs.is_none()),
        }
    }
}

#[test]
#[ignore = "requires FFmpeg ebur128 with true-peak support"]
fn peak_bandwidth_and_tail() {
    for rate in [44100, 48000, 96000, 192000, 384000] {
        let (rust, ff) = compare(Case::mono(rate, rate, Wave::Intersample));
        let expected = 20. * 1.1_f64.log10();
        close(rust.true_peak_dbtp, expected, 0.001);
        assert!(rust.sample_peak_dbfs.unwrap() < 0.);
        close(rust.sample_peak_dbfs, 20. * ff.sample.log10(), 0.01);
        if rate <= 96000 {
            close(rust.true_peak_dbtp, 20. * ff.tp.log10(), 0.03);
        }
    }
    for frames in [24000, 24576] {
        let (rust, _) = compare(Case::mono(48000, frames, Wave::EndPair));
        assert_eq!(rust.sample_peak_dbfs, Some(0.));
    }
}

#[test]
#[ignore = "full clip.loudness budget, requires FFmpeg ebur128 and ametadata"]
fn sparse_islands_at_the_request_limit() {
    for case in [44100, 48000, 96000]
        .into_iter()
        .flat_map(|rate| [1, 2].map(|n| Case::max_length(rate, n, 0.)))
        .chain([Case::max_length(48000, 1, 1e-5)])
    {
        let (rust, ff) = compare(case);
        close(rust.integrated_lufs, ff.i, 0.02);
        close(rust.max_momentary_lufs, ff.max_m, 0.002);
        close(rust.max_short_term_lufs, ff.max_s, 0.002);
        close(rust.range_lu, ff.lra, 0.02);
        // FFmpeg exports peaks as linear amplitudes rounded to 0.001.
        close(
            rust.sample_peak_dbfs.map(|db| 10_f64.powf(db / 20.)),
            ff.sample,
            0.00051,
        );
        close(
            rust.true_peak_dbtp.map(|db| 10_f64.powf(db / 20.)),
            ff.tp,
            0.0015,
        );
    }
}
