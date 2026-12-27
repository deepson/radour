// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional CPU-only probe. No devices, media files or workspace renders.
use daw_lab_audio::loudness::{
    LoudnessMeter,
    normalize::{Outcome, plan},
};
use std::f64::consts::TAU;
use std::hint::black_box;
use std::time::Instant;

#[test]
#[ignore = "timing probe, run on an idle machine with package optimization enabled"]
fn two_pass_stereo_throughput() {
    const RATE: u32 = 48000;
    const SECONDS: usize = 60;
    const BLOCK: usize = 4096;
    let input: Vec<f32> = (0..BLOCK)
        .flat_map(|i| {
            let phase = TAU * i as f64 / BLOCK as f64;
            [
                (0.8 * (85.0 * phase).sin()) as f32,
                (0.25 * (617.0 * phase).cos()) as f32,
            ]
        })
        .collect();
    let mut buffer = vec![0.0; input.len()];
    let mut totals = Vec::new();
    for pass in 0..4 {
        let start = Instant::now();
        let mut m = LoudnessMeter::new(RATE, 2).unwrap();
        let frames = SECONDS * RATE as usize;
        for i in (0..frames).step_by(BLOCK) {
            let n = (frames - i).min(BLOCK);
            m.push_interleaved(black_box(&input[..n * 2])).unwrap();
        }
        let measured = start.elapsed().as_secs_f64();
        let p = plan(m, -23.0, -1.0).unwrap();
        let planned = start.elapsed().as_secs_f64();
        let mut m = LoudnessMeter::new(RATE, 2).unwrap();
        for i in (0..frames).step_by(BLOCK) {
            let n = (frames - i).min(BLOCK);
            let block = &mut buffer[..n * 2];
            block.copy_from_slice(black_box(&input[..n * 2]));
            p.apply(block).unwrap();
            m.push_interleaved(block).unwrap();
        }
        let v = p.verify(&m.finish()).unwrap();
        let total = start.elapsed().as_secs_f64();
        assert_eq!(v.outcome, Outcome::TargetMet);
        assert!(v.target_error_lu.abs() <= 1e-5);
        if pass > 0 {
            println!(
                "Input {measured:.6} s, plan {:.6} s, render and verify {:.6} s",
                planned - measured,
                total - planned
            );
            totals.push(total);
        }
    }
    totals.sort_by(f64::total_cmp);
    println!(
        "48 kHz stereo, {SECONDS} s, {BLOCK} frames per block. Seconds {totals:.6?}, median {:.1}x realtime",
        SECONDS as f64 / totals[1]
    );
}
