// SPDX-License-Identifier: GPL-3.0-or-later
//! Run via tools/lab/perf/automation_vectors.py, which builds the reference
//! executable from this checkout's Waf metadata and its real libevoral.
use daw_lab_audio::automation::{Curve, PreparedCurve};
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::{Command, Stdio};

#[test]
#[ignore = "requires the matching Waf libevoral"]
fn compare_native_vectors() {
    let mut cases = String::new();
    let mut computed = Vec::<f32>::new();
    let mut spans = Vec::new();
    for rate in [44100i64, 48000, 88200, 96000, 192000] {
        let ticks = 508032000 / rate;
        for law in ["linear", "log", "gain", "step", "spline"] {
            for n in [0, 1, 2, 3, 7, 23] {
                // The native spline uses absolute cubic coefficients, only
                // for region-relative time. Do not feed absolute SMPTE offsets.
                let base = if law == "spline" { 0 } else { rate * 3773 };
                let mut curve = Curve {
                    mode: law.to_string(),
                    upper: 2.,
                    knots: vec![],
                    points: vec![],
                };
                let mut points = String::new();
                for i in 0..n {
                    let when = base + 12 + i * 349 + i * i * 19;
                    let fraction = if law == "spline" && i % 3 == 1 {
                        ticks / 3
                    } else {
                        0
                    };
                    let tick = when * ticks + fraction;
                    let value = [0.25, 1.3, 1.3, 0.11, 0.001, 0.8, 1.75, 0.93][i as usize % 8];
                    curve.points.push((when, value));
                    curve.knots.push(tick as f64 / ticks as f64);
                    writeln!(points, "{tick} {value}").unwrap();
                }
                let prepared = PreparedCurve::new(&curve, ticks, 1.).unwrap();
                let mut blocks = Vec::new();
                for len in [1, 2, 3, 7, 31, 64, 127, 256, 512, 1024, 4096] {
                    for start in [0, 9, 12, 13, 72, 379, 380, 381, 558, 1472, 8192, 36000] {
                        blocks.push((
                            (base + start) * ticks,
                            (base + start + len) * ticks,
                            len as usize,
                        ));
                    }
                }
                writeln!(cases, "{law} {n} {}\n{points}", blocks.len()).unwrap();
                for (start, end, len) in blocks {
                    writeln!(cases, "{start} {end} {len}").unwrap();
                    let at = computed.len();
                    computed.resize(at + len, 0.);
                    prepared.fill(start, end, &mut computed[at..]).unwrap();
                    spans.push((at, rate, law, n, start, end, len));
                }
            }
        }
    }
    let mut child = Command::new(std::env::var_os("RADOUR_EVORAL_ORACLE").unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let sender = std::thread::spawn(move || input.write_all(cases.as_bytes()));
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "native oracle: {}", output.status);
    sender.join().unwrap().unwrap();
    assert_eq!(output.stdout.len(), computed.len() * 4);
    let mut changed = std::collections::BTreeMap::new();
    let mut max_error = 0f32;
    for (i, (bytes, &value)) in output
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .zip(&computed)
        .enumerate()
    {
        let expected = f32::from_ne_bytes(*bytes);
        assert!(expected.is_finite() && value.is_finite());
        if expected.to_bits() != value.to_bits() {
            let block = spans[spans.partition_point(|s| s.0 <= i) - 1];
            let entry =
                changed
                    .entry(block.2)
                    .or_insert((0usize, block, i - block.0, expected, value));
            entry.0 += 1;
            max_error = max_error.max((value - expected).abs());
        }
    }
    println!(
        "{} vectors, {} samples. Nonidentical float bits by law {changed:?}. Largest absolute difference {max_error:.9}",
        spans.len(),
        computed.len()
    );
    assert!(changed.is_empty());
}
