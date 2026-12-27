// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional comparison with AudioGrapher::SilenceTrimmer from this checkout.
//! Synthetic, finite samples only. No engine, sound devices or files of music.
use daw_lab_audio::loudness::edges::{EdgeAnalyzer, EdgeSettings, EdgeStatus};
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};

#[path = "support/loudness_edges_signal.rs"]
mod signal;

const DRIVER: &str = r#"
#include <algorithm>
#include <cassert>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <vector>
#include "audiographer/general/silence_trimmer.h"
using namespace AudioGrapher;

template<class T> T get () {
    T value;
    assert (fread (&value, sizeof (T), 1, stdin) == 1);
    return value;
}

struct Collector : Sink<float> {
    std::vector<float> output;
    unsigned completed = 0;
    void process (ProcessContext<float> const& c) override {
        if (c.samples ()) output.insert (output.end (), c.data (), c.data () + c.samples ());
        if (c.has_flag (ProcessContext<float>::EndOfInput)) ++completed;
    }
};

int main () {
    auto total = get<uint32_t> ();
    for (unsigned i = 0; i < total; ++i) {
        auto threshold = get<float> ();
        auto channels = get<uint32_t> ();
        auto frames = get<uint32_t> ();
        auto block = get<uint32_t> ();
        auto before = get<uint32_t> ();
        auto after = get<uint32_t> ();
        std::vector<float> buffer (block * channels);
        auto sink = std::make_shared<Collector> ();
        SilenceTrimmer<float> trimmer (buffer.size (), threshold);
        trimmer.set_trim_beginning (true);
        trimmer.set_trim_end (true);
        trimmer.add_silence_to_beginning (before);
        trimmer.add_silence_to_end (after);
        trimmer.add_output (sink);
        for (unsigned start = 0; start < frames; start += block) {
            unsigned n = std::min (frames - start, block) * channels;
            assert (fread (buffer.data (), sizeof (float), n, stdin) == n);
            ProcessContext<float> c (buffer.data (), n, channels);
            if (start + block >= frames) c.set_flag (ProcessContext<float>::EndOfInput);
            trimmer.process (c);
        }
        assert (sink->completed == 1 && sink->output.size () % channels == 0);
        uint32_t samples = sink->output.size ();
        assert (fwrite (&samples, sizeof (samples), 1, stdout) == 1);
        if (samples) assert (fwrite (sink->output.data (), sizeof (float), samples, stdout) == samples);
    }
}
"#;

fn compile(exe: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut compiler = Command::new("c++")
        .current_dir(root)
        .args([
            "-std=c++17",
            "-O2",
            "-fno-fast-math",
            "-Ilibs/audiographer",
            "-Ilibs/pbd",
            "-x",
            "c++",
            "-",
            "-o",
        ])
        .arg(exe)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    compiler
        .stdin
        .take()
        .unwrap()
        .write_all(DRIVER.as_bytes())
        .unwrap();
    assert!(compiler.wait().unwrap().success());
}

struct Case {
    db: f32,
    channels: usize,
    block: usize,
    pcm: Vec<f32>,
    quiet_inside: bool,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for db in [
        -320.0_f32, -318.8, -200.0, -120.0, -90.0, -72.3, -60.0, -37.25, -20.0, -3.0,
    ] {
        let amplitude = if db > -318.8 {
            10.0_f32.powf(0.05 * db)
        } else {
            0.0
        };
        for channels in [1, 2, 6, 64] {
            for block in [1, 7, 64, 257, 4096] {
                let mut pcm = vec![0.0; 583 * channels];
                pcm[0] = -amplitude;
                pcm[2 * channels - 1] = amplitude;
                pcm[24 * channels - 1] = -amplitude.next_up();
                pcm[120 * channels] = 0.875;
                pcm[351 * channels] = -1.25;
                pcm[513 * channels] = amplitude.next_up();
                pcm[582 * channels] = -amplitude;
                cases.push(Case {
                    db,
                    channels,
                    block,
                    pcm,
                    quiet_inside: false,
                });
            }
        }
    }
    for block in [1, 64, 257, 4096] {
        for pcm in [
            vec![0.0; 777 * 2],
            vec![-0.2, 0.2],
            vec![0.0, 1.0, 0.0, 0.0],
            vec![0.0, 0.0, -0.5, 0.0],
        ] {
            cases.push(Case {
                db: -90.0,
                channels: 2,
                block,
                pcm,
                quiet_inside: false,
            });
        }
        let mut pcm = vec![0.0007; 777];
        pcm[0] = -0.5;
        pcm[776] = 0.5;
        cases.push(Case {
            db: -60.0,
            channels: 1,
            block,
            pcm,
            quiet_inside: true,
        });
    }
    cases
}

fn read_native(exe: &Path, cases: &[Case]) -> Vec<u8> {
    let mut file = tempfile::tempfile().unwrap();
    let mut writer = BufWriter::new(&mut file);
    writer
        .write_all(&(cases.len() as u32).to_ne_bytes())
        .unwrap();
    for case in cases {
        writer.write_all(&case.db.to_ne_bytes()).unwrap();
        for n in [
            case.channels,
            case.pcm.len() / case.channels,
            case.block,
            13,
            31,
        ] {
            writer.write_all(&(n as u32).to_ne_bytes()).unwrap();
        }
        for sample in &case.pcm {
            writer.write_all(&sample.to_ne_bytes()).unwrap();
        }
    }
    writer.flush().unwrap();
    drop(writer);
    file.rewind().unwrap();
    let output = Command::new(exe).stdin(file).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
#[ignore = "requires C++17 and the AudioGrapher source tree"]
fn thresholds_frames_and_padding_match_export_and_internal_quiet_pcm_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("trimmer");
    compile(&exe);
    let cases = cases();
    let data = read_native(&exe, &cases);
    let mut rest = data.as_slice();
    let mut exact = 0;
    let mut differences = Vec::new();
    for case in cases {
        let Case {
            db,
            channels,
            block,
            pcm,
            quiet_inside,
        } = case;
        let settings = EdgeSettings {
            threshold_dbfs: db,
            pad_before: 13,
            pad_after: 31,
            ..Default::default()
        };
        let mut analyzer = EdgeAnalyzer::new(48000, channels as u16, settings).unwrap();
        for chunk in pcm.chunks(channels * block) {
            analyzer.push_interleaved(chunk).unwrap();
        }
        let report = analyzer.finish().unwrap();
        let size = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as usize;
        rest = &rest[4..];
        let (bytes, tail) = rest.split_at(size * 4);
        rest = tail;
        let Some(plan) = report.plan else {
            assert_eq!(report.status, EdgeStatus::Silence);
            assert_eq!(size, 0);
            continue;
        };
        assert_eq!(
            size,
            plan.output_frames as usize * channels,
            "db {db} channels {channels} block {block}"
        );
        let mut rendered = vec![0.0; size];
        let start = settings.pad_before as usize * channels;
        let src = &pcm[plan.source_start as usize * channels..plan.source_end as usize * channels];
        rendered[start..start + src.len()].copy_from_slice(src);
        let mut changed = 0;
        for (&ours, &raw) in rendered.iter().zip(bytes.as_chunks::<4>().0) {
            let native = f32::from_ne_bytes(raw);
            if ours != native {
                assert!(
                    quiet_inside,
                    "db {db} channels {channels} block {block}, {ours} != {native}"
                );
                assert_eq!((ours, native), (0.0007, 0.0));
                changed += 1;
            } else {
                exact += 1;
            }
        }
        if quiet_inside {
            assert_eq!(changed == 0, block >= pcm.len());
            differences.push((block, changed));
        }
    }
    assert!(rest.is_empty());
    assert_eq!(differences.len(), 4);
    println!(
        "Exact samples {exact}, interior samples zeroed by AudioGrapher (block, count) {differences:?}"
    );
    quiet_bursts(&exe);
}

fn quiet_bursts(exe: &Path) {
    // All starts and ends, including gaps, occur only in the second plane.
    let mut cases = Vec::new();
    for middle_db in [-68.0, -52.0] {
        let signal = signal::bursts(48000, middle_db);
        for db in [-90.0, -76.0, -60.0] {
            for block in [1, 64, 257, 4096] {
                cases.push(Case {
                    db,
                    channels: 2,
                    block,
                    pcm: signal.iter().flat_map(|&v| [0.0, v]).collect(),
                    quiet_inside: true,
                });
            }
        }
    }
    let bytes = read_native(exe, &cases);
    let mut rest = bytes.as_slice();
    let mut exact_boundaries = 0;
    let mut no_signal = 0;
    let mut zeroed = 0;
    for case in cases {
        let settings = EdgeSettings {
            threshold_dbfs: case.db,
            pad_before: 13,
            pad_after: 31,
            ..Default::default()
        };
        let mut m = EdgeAnalyzer::new(48000, 2, settings).unwrap();
        for input in case.pcm.chunks(2 * case.block) {
            m.push_interleaved(input).unwrap();
        }
        let r = m.finish().unwrap();
        let size = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as usize;
        rest = &rest[4..];
        let (raw, tail) = rest.split_at(size * 4);
        rest = tail;
        let output: Vec<f32> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&v| f32::from_ne_bytes(v))
            .collect();
        let Some(p) = r.plan else {
            assert_eq!(case.db, -60.0);
            assert!(output.is_empty());
            no_signal += 1;
            continue;
        };
        let threshold = 10.0_f32.powf(0.05 * case.db);
        assert_eq!(size, 2 * p.output_frames as usize);
        let source = &case.pcm[2 * p.source_start as usize..2 * p.source_end as usize];
        let selected = &output[26..size - 62];
        assert_eq!(source.first_chunk::<2>(), selected.first_chunk::<2>());
        assert_eq!(source.last_chunk::<2>(), selected.last_chunk::<2>());
        assert!(source[1].abs() > threshold && source[source.len() - 1].abs() > threshold);
        assert!(
            output[..26]
                .iter()
                .chain(&output[size - 62..])
                .all(|&x| x == 0.0)
        );
        for (&ours, &theirs) in source.iter().zip(selected) {
            if ours != theirs {
                assert!(ours.abs() <= threshold && theirs == 0.0);
                zeroed += 1;
            }
        }
        exact_boundaries += 1;
    }
    assert!(rest.is_empty());
    assert_eq!((exact_boundaries, no_signal), (20, 4));
    assert!(zeroed > 0);
    println!(
        "Noise-like bursts: {exact_boundaries} equal boundaries, {no_signal} all below threshold, {zeroed} interior samples zeroed by the reference"
    );
}
