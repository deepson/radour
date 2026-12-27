// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional CPU-only measurement. No device callbacks, UI or file I/O.
use daw_lab_audio::ballistics::{MeterBank, MeterKind::*, MeterReading, MeterSettings};
use std::f64::consts::TAU;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[test]
#[ignore = "timing probe, run on an idle machine with package optimization enabled"]
fn one_thread_sixty_four_stereo_strips() {
    const RATE: u32 = 48000;
    const STRIPS: usize = 64;
    let mut banks: Vec<_> = (0..STRIPS)
        .map(|i| {
            let kind = [Peak, K14, Vu, Din, Ebu][i % 5];
            MeterBank::new(
                RATE,
                2,
                MeterSettings {
                    kind,
                    ..MeterSettings::default()
                },
            )
            .unwrap()
        })
        .collect();
    let mut out = [MeterReading::default(); 2];
    let channels = [83.0, 511.0].map(|cycles| {
        (0..4096)
            .map(|i| (0.25 * (TAU * f64::from(i) * cycles / 4096.0).sin()) as f32)
            .collect::<Vec<_>>()
    });
    for frames in [64, 512, 4096] {
        let input = [&channels[0][..frames], &channels[1][..frames]];
        let mut elapsed = Vec::new();
        let rounds = (RATE as usize * 2).div_ceil(frames);
        for pass in 0..4 {
            let start = Instant::now();
            for _ in 0..rounds {
                for bank in &mut banks {
                    bank.process_planar(black_box(&input)).unwrap();
                    bank.read_all(&mut out).unwrap();
                    black_box(out);
                }
            }
            let micros = start.elapsed().as_secs_f64() * 1e6 / rounds as f64;
            if pass != 0 {
                elapsed.push(micros);
            }
        }
        elapsed.sort_by(f64::total_cmp);
        let budget = frames as f64 * 1e6 / f64::from(RATE);
        println!(
            "{frames} frames, {STRIPS} stereo strips, microseconds per block {elapsed:.3?}, median {:.2}% of nominal audio duration",
            elapsed[1] / budget * 100.0
        );
    }
    for gap in [
        Duration::from_millis(40),
        Duration::from_secs(60),
        Duration::MAX,
    ] {
        let mut micros = Vec::new();
        for _ in 0..201 {
            for bank in &mut banks {
                bank.process_planar(&[&channels[0][..512], &channels[1][..512]])
                    .unwrap();
            }
            let start = Instant::now();
            for bank in &mut banks {
                bank.advance_idle(black_box(gap));
                bank.read_all(&mut out).unwrap();
                black_box(out);
            }
            let elapsed = start.elapsed().as_secs_f64() * 1e6;
            micros.push(elapsed);
        }
        micros.sort_by(f64::total_cmp);
        println!(
            "{gap:?} idle advancement for {STRIPS} stereo strips, median {:.3} us",
            micros[100]
        );
    }
}
