// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Standalone probe of the actual offline analyser, Vamp plug-ins,
//! selection reader and Radour C ABI. Never starts an engine or opens a device.
use super::{Case, Wave, write_pcm};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

#[test]
#[ignore = "requires optimised RADOUR_ANALYSIS_LIB, C++17, nlohmann-json, FFTW3f and Vamp SDK"]
fn selection_host() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("loudness-limits");
    let lib = std::env::var_os("RADOUR_ANALYSIS_LIB").expect("path to libradour_analysis.a");
    // ExportAnalysis only needs these two types from the full session headers.
    std::fs::create_dir(dir.path().join("ardour")).unwrap();
    std::fs::write(
        dir.path().join("ardour/types.h"),
        "using samplecnt_t = int64_t; namespace ARDOUR { struct PeakData { float min, max; }; }",
    )
    .unwrap();
    let status = Command::new("c++")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .args([
            "-std=c++17",
            "-O2",
            "-fno-fast-math",
            "-ffp-contract=off",
            "-pthread",
            "-I",
        ])
        .arg(dir.path())
        .args([
            "-Ilibs",
            "-Ilibs/pbd",
            "-Ilibs/ardour",
            "-Ilibs/audiographer",
            "-Itools/lab/engine",
            "rust-daw/crates/audio/tests/loudness_limits/selection.cc",
            "libs/vamp-plugins/EBUr128.cpp",
            "libs/vamp-plugins/ebu_r128_proc.cc",
            "libs/vamp-plugins/TruePeak.cpp",
        ])
        .arg(lib)
        .args([
            "-Wl,--gc-sections",
            "-Wl,--exclude-libs,libradour_analysis.a",
            "-lfftw3f",
            "-lvamp-sdk",
            "-ldl",
            "-lm",
            "-o",
        ])
        .arg(&exe)
        .status()
        .unwrap();
    assert!(status.success());
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(Result::unwrap);
    let bytes = lines.next().unwrap().parse::<usize>().unwrap();
    println!("8 graph rows with test envelope and line break = {bytes} bytes");
    assert!(bytes < 4 * 1024 * 1024);
    let mut buffer = Vec::new();
    let mut read = |case: Case, valid_length: bool| {
        for field in [case.rate, u32::from(case.channels), case.frames] {
            input.write_all(&field.to_ne_bytes()).unwrap();
        }
        if valid_length {
            case.stream(|block| write_pcm(block, &mut input, &mut buffer));
        }
        let line = lines.next().unwrap();
        println!("{case:?} {line}");
        let row: Value = serde_json::from_str(&line).unwrap();
        if row.get("error").is_none() {
            assert_eq!(row["analyzed"], case.frames);
            assert_eq!(row["channels"], case.channels);
            for key in [
                "sample_dbfs",
                "true_dbtp",
                "integrated_lufs",
                "short_lufs",
                "momentary_lufs",
                "range_lu",
            ] {
                assert!(row[key].is_null() || row[key].as_f64().unwrap().is_finite());
            }
            assert_eq!(
                row["integrated_source"].is_null(),
                row["integrated_lufs"].is_null()
            );
        }
        row
    };
    for (n, expected) in [
        (19199, None),
        (19200, Some("radour")),
        (23999, Some("radour")),
        (24000, Some("radour")),
        (237568, Some("radour")),
        (237569, Some("ardour")),
        (240000, Some("ardour")),
    ] {
        let row = read(Case::mono(48000, n, Wave::Tone(0.1)), true);
        assert_eq!(row["integrated_source"].as_str(), expected);
        if expected == Some("radour") {
            assert!((row["integrated_lufs"].as_f64().unwrap() + 23.004).abs() < 0.01);
        }
    }
    for n in [23999, 24000, 237568, 237569] {
        let case = Case::mono(48000, n, Wave::LastStep(0.01));
        let row = read(case, true);
        if row["integrated_source"] == "radour" {
            let rust = case.measure().integrated_lufs.unwrap();
            assert!((row["integrated_lufs"].as_f64().unwrap() - rust).abs() < 1e-8);
        }
    }
    for channels in [1, 2] {
        let page = 8192 / u32::from(channels);
        for n in [page - 1, page, page + 1] {
            for wave in [Wave::EndPair, Wave::EarlierPeak] {
                let case = Case {
                    channels,
                    ..Case::mono(48000, n, wave)
                };
                let row = read(case, true);
                let rust = case.measure();
                let sample = row["sample_dbfs"].as_f64().unwrap();
                assert!((sample - rust.sample_peak_dbfs.unwrap()).abs() < 0.00001);
                assert!(rust.true_peak_dbtp.unwrap() > 0.);
                let tp = row["native"]["true_dbtp"].as_f64().unwrap();
                assert!((tp - rust.true_peak_dbtp.unwrap()).abs() < 0.02);
                let column = (n - 2) / ((n + 1) / 800 + 1);
                assert_eq!(
                    row["native"]["first_channel_overs"],
                    serde_json::json!([column])
                );
            }
        }
    }
    let row = read(Case::mono(48000, 288000, Wave::Tone(0.)), true);
    assert!(row["sample_dbfs"].is_null() && row["integrated_lufs"].is_null());
    for (n, wave) in super::range_cases() {
        let row = read(Case::mono(48000, n, wave), true);
        assert!(row.get("error").is_none());
        let visible = row["native"]["visible_s"].as_u64().unwrap();
        let range = row["native"]["range_lu"].as_f64().unwrap();
        match (n, wave) {
            (475136, _) => {
                assert_eq!(visible, 19);
                assert_eq!(range, 0.);
            }
            (475137, _) => {
                assert_eq!(visible, 20);
                assert!((range - 4.8).abs() < 0.001);
            }
            (1440000, Wave::Tone(level)) => {
                assert_eq!(visible, if level == 0.1 { 60 } else { 0 });
                assert_eq!(range, 0.);
            }
            (960000, Wave::Tone(0.001)) => {
                assert_eq!(visible, 0);
                assert!((range - 0.8).abs() < 0.001);
            }
            (_, Wave::Steps) if n < 480000 => assert_eq!(range, 0.),
            _ => {}
        }
    }
    let row = read(Case::mono(48000, 1, Wave::Invalid), true);
    assert_eq!(row["error"], "analysis_failed");
    for rate in [44100, 48000, 96000] {
        for channels in [1, 2] {
            let case = Case::max_length(rate, channels, 0.);
            let over = Case {
                frames: case.frames + 1,
                ..case
            };
            assert_eq!(read(over, false)["error"], "analysis_limit");
            let row = read(case, true);
            assert_eq!(row["integrated_source"], "radour");
            let rust = case.measure();
            assert!(
                (row["integrated_lufs"].as_f64().unwrap() - rust.integrated_lufs.unwrap()).abs()
                    < 1e-8
            );
            assert!(rust.range_lu.unwrap() > 23.8);
        }
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}
