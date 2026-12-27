// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Case, Wave};

// Independent direct-form I filtering at exactly 48 kHz. Coefficients from
// BS.1770 Annex 1 tables 1 and 2. No calls to the meter's biquads, rolling
// segments, energy history, gating code or FFmpeg's quantised histogram.
fn biquad(pcm: &mut [f64], b: [f64; 3], a: [f64; 2]) {
    let (mut x1, mut x2, mut y1, mut y2) = (0., 0., 0., 0.);
    for sample in pcm {
        let y = b[0] * *sample + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
        (x1, x2, y1, y2) = (*sample, x1, y, y1);
        *sample = y;
    }
}

pub(super) fn integrated(case: Case) -> (f64, f64, usize) {
    assert_eq!((case.rate, case.channels), (48000, 1));
    let mut pcm: Vec<_> = (0..case.frames)
        .map(|i| f64::from(case.signal(i)))
        .collect();
    biquad(
        &mut pcm,
        [1.53512485958697, -2.69169618940638, 1.19839281085285],
        [-1.69065929318241, 0.73248077421585],
    );
    biquad(
        &mut pcm,
        [1., -2., 1.],
        [-1.99004745483398, 0.99007225036621],
    );
    let db = |z: f64| -0.691 + 10. * z.log10();
    let mut windows: Vec<_> = pcm
        .windows(19200)
        .step_by(4800)
        .map(|w| w.iter().map(|x| x * x).sum::<f64>() / 19200.)
        .filter(|&z| db(z) > -70.)
        .collect();
    let level = |w: &[f64]| db(w.iter().sum::<f64>() / w.len() as f64);
    let gate = level(&windows) - 10.;
    windows.retain(|&z| db(z) > gate);
    (level(&windows), gate, windows.len())
}

#[test]
fn no_short_window_one_window_and_resolved_range_are_distinct() {
    for (n, expected) in [
        (143999, None),
        (144000, Some(0.)),
        (163200, Some(0.61473)),
        (288000, Some(10.89495)),
    ] {
        let report = Case::mono(48000, n, Wave::Steps).measure();
        if let Some(expected) = expected {
            assert!((report.range_lu.unwrap() - expected).abs() < 0.00001);
        } else {
            assert_eq!(report.range_lu, None);
        }
    }
}
