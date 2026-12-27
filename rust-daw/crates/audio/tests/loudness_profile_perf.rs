// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional CPU-only throughput probe. Keep concurrent builds and I/O away.
use daw_lab_audio::loudness::profile::{LoudnessProfile, ProfilePoint};
use std::f64::consts::TAU;
use std::hint::black_box;
use std::time::Instant;

#[test]
#[ignore = "timing probe, run on an idle machine with package optimization enabled"]
fn stereo_profile_throughput() {
    const RATE: u32 = 48000;
    const SECONDS: usize = 300;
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
    let mut spans = Vec::new();
    for pass in 0..4 {
        let start = Instant::now();
        let mut profile = LoudnessProfile::new(RATE, 2, 0).unwrap();
        let mut sink = |point: ProfilePoint| {
            black_box(point);
        };
        let mut frames = SECONDS * RATE as usize;
        while frames > 0 {
            let n = frames.min(BLOCK);
            profile
                .push_interleaved(black_box(&input[..n * 2]), &mut sink)
                .unwrap();
            frames -= n;
        }
        let total = profile.finish(sink);
        let elapsed = start.elapsed().as_secs_f64();
        assert_eq!(total.points, 10 * SECONDS as u64);
        assert_eq!(total.end, SECONDS as u64 * u64::from(RATE));
        assert_eq!(total.full_scale_samples, 0);
        if pass > 0 {
            spans.push(elapsed);
        }
    }
    spans.sort_by(f64::total_cmp);
    println!(
        "48 kHz stereo, {SECONDS} s, {BLOCK} frames per block. Seconds {spans:.6?}, median {:.1}x realtime",
        SECONDS as f64 / spans[1]
    );
}
