// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional one-thread CPU probe. No files, audio device callbacks or UI.
use daw_lab_audio::spectrum::{RTA_STEP, Rta, RtaSpeed, RtaWarp, SelectionFft};
use std::f64::consts::TAU;
use std::hint::black_box;
use std::time::Instant;

fn time(label: &str, seconds: usize, mut pass: impl FnMut()) {
    let mut measurements = Vec::new();
    for index in 0..4 {
        let start = Instant::now();
        pass();
        let elapsed = start.elapsed().as_secs_f64();
        if index != 0 {
            measurements.push(elapsed);
        }
    }
    measurements.sort_by(f64::total_cmp);
    println!(
        "{label} {seconds} s stereo 48 kHz, elapsed {measurements:.6?} s, median {:.2}x playback",
        seconds as f64 / measurements[1]
    );
}

#[test]
#[ignore = "timing probe, run on an idle machine with package optimization enabled"]
fn selection_and_perceptual_worker_cost() {
    const RATE: u32 = 48000;
    let input: Vec<f32> = (0..RTA_STEP)
        .flat_map(|i| {
            let t = TAU * i as f64 / RTA_STEP as f64;
            [
                (0.8 * (43.0 * t).sin()) as f32,
                (0.25 * (617.0 * t).cos()) as f32,
            ]
        })
        .collect();
    let mut fft = SelectionFft::new(RATE, 2).unwrap();
    let mut rta = Rta::new(RATE, 2, RtaSpeed::Moderate, RtaWarp::Medium).unwrap();
    time("Selection", 60, || {
        fft.reset();
        let frames = 60 * RATE as usize;
        for offset in (0..frames).step_by(RTA_STEP) {
            let count = (frames - offset).min(RTA_STEP);
            fft.push_interleaved(black_box(&input[..count * 2]))
                .unwrap();
        }
        let row = black_box(fft.finalize().unwrap());
        assert_eq!(row.frames, frames as u64);
        assert!(row.peak.is_some());
    });
    time("RTA", 2, || {
        rta.reset();
        let frames = 2 * RATE as usize;
        for offset in (0..frames).step_by(RTA_STEP) {
            let count = (frames - offset).min(RTA_STEP);
            if rta
                .push_interleaved(black_box(&input[..count * 2]))
                .unwrap()
                > 0
            {
                black_box(rta.latest().unwrap());
            }
        }
        assert_eq!(
            rta.latest().unwrap().end,
            (frames / RTA_STEP * RTA_STEP) as u64
        );
    });
}
