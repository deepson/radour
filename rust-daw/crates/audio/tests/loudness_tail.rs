// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Final two equal samples produce a peak halfway between them.
//! Reference for clip.loudness, including the native 8192-sample boundaries.
use daw_lab_audio::loudness::LoudnessMeter;

#[test]
fn final_pair_is_not_lost_to_interpolator_delay() {
    for channels in [1, 2] {
        let page = 8192 / usize::from(channels);
        let silent = vec![0.; page];
        for n in [page - 1, page, page + 1, 2 * page] {
            for (earlier, end) in [(0_f32, 1_f32), (0.65, 0.8)] {
                let mut pcm = vec![0.; n];
                pcm[1024..1026].fill(earlier);
                pcm[n - 2..].fill(-end);
                let mut meter = LoudnessMeter::new(48000, channels).unwrap();
                for block in pcm.chunks(page) {
                    if channels == 1 {
                        meter.push_interleaved(block).unwrap();
                    } else {
                        // Test the final peak in the second channel alone.
                        meter.push_planar(&[&silent[..block.len()], block]).unwrap();
                    }
                }
                let report = meter.finish();
                let sample = 20. * f64::from(end).log10();
                let peak = report.true_peak_dbtp.unwrap();
                assert_eq!(report.frames, n as u64);
                assert!(report.integrated_lufs.is_none());
                assert!((report.sample_peak_dbfs.unwrap() - sample).abs() < 1e-8);
                // 4x, 64-tap Blackman-windowed sinc. Even the second, quieter
                // case clips between samples despite a negative sample peak.
                assert!((peak - sample - 2.08960).abs() < 0.00001);
                assert!(peak > 0.);
            }
        }
    }
}
