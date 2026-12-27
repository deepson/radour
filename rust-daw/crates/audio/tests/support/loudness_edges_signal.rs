// SPDX-License-Identifier: GPL-3.0-or-later
//! One second of synthetic, noise-like bursts. This is a threshold probe,
//! not a recording or a speech model. All levels are peak bounds in dBFS.
pub fn bursts(rate: u32, middle_db: f64) -> Vec<f32> {
    let at = |ms: usize| rate as usize * ms / 1000;
    let mut pcm = vec![0.0; rate as usize];
    let mut seed = 193_u32;
    let mut previous = 0.0;
    for (begin, end, db) in [(120, 260, -68.0), (425, 475, middle_db), (740, 880, -68.0)] {
        let start = at(begin);
        let stop = at(end);
        let amplitude = 10.0_f64.powf(db / 20.0);
        let fade = at(4);
        for (i, sample) in pcm[start..stop].iter_mut().enumerate() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let current = f64::from(seed) / f64::from(u32::MAX);
            let edge = i.min(stop - start - i - 1).min(fade) as f64 / fade as f64;
            *sample = (amplitude * edge * (current - previous)) as f32;
            previous = current;
        }
    }
    // A small gap inside the first burst and a longer one inside the last.
    pcm[at(175)..at(177)].fill(0.0);
    pcm[at(799)..at(823)].fill(0.0);
    pcm
}
