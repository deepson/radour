// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-03. Reference time comes from the sum of all elapsed nanoseconds
//! and submitted PCM frames, without rounding per tick or per callback.
use daw_lab_audio::ballistics::{
    MeterBank,
    MeterKind::{self, *},
    MeterReading, MeterSettings,
};
use std::time::Duration;

fn meter(rate: u32, channels: u16, kind: MeterKind, release: u16) -> MeterBank {
    MeterBank::new(
        rate,
        channels,
        MeterSettings {
            kind,
            hold_ms: 50,
            falloff_tenths: release,
        },
    )
    .unwrap()
}

#[test]
fn short_pauses_around_real_callbacks_preserve_elapsed_time() {
    for rate in [44100, 48000, 96000, 192000] {
        let mut m = meter(rate, 2, Peak, 120);
        m.process_interleaved(&[1., 0.5]).unwrap();
        m.read(0).unwrap();
        let gap = Duration::from_nanos(500_000_000 / u64::from(rate));
        let repeats = rate / 25;
        for _ in 0..repeats {
            m.advance_idle(gap);
            m.process_silence(1).unwrap();
        }
        let frames = u128::from(repeats)
            + gap.as_nanos() * u128::from(repeats) * u128::from(rate) / 1_000_000_000;
        let expected = -12. * frames as f64 / f64::from(rate);
        let row = m.read(0).unwrap();
        println!(
            "{rate} Hz, elapsed {frames} frames, expected {expected:.8} dBFS, observed {row:?}"
        );
        assert!((f64::from(row.peak_dbfs.unwrap()) - expected).abs() < 0.00001);
        assert_ne!(row.held_dbfs, Some(0.));
    }
}

#[test]
fn repeated_fractional_ticks_reach_the_same_digital_peak_as_one_pause() {
    let mut max_error = 0_f64;
    for rate in [44100, 48000, 96000, 192000, 384000] {
        for release in [1, 66, 133, 320] {
            let mut once = meter(rate, 1, Peak, release);
            let mut stepped = meter(rate, 1, Peak, release);
            for bank in [&mut once, &mut stepped] {
                bank.process_interleaved(&[0.01]).unwrap();
            }
            let step = Duration::from_nanos(27777);
            let count = 36001;
            once.advance_idle(step * count);
            for _ in 0..count {
                stepped.advance_idle(step);
            }
            let reference = once.read(0).unwrap();
            let actual = stepped.read(0).unwrap();
            let error = f64::from((reference.peak_dbfs.unwrap() - actual.peak_dbfs.unwrap()).abs());
            max_error = max_error.max(error);
            assert_eq!(actual.held_dbfs, None);
            assert_eq!(actual.frames, 0);
            assert_eq!(actual.max_sample_peak, 0.01);
        }
    }
    println!("36,001 idle ticks, maximum error {max_error:.8} dB");
    assert!(max_error < 0.00001, "{max_error}");
}

#[test]
fn extremely_long_idle_does_not_move_the_four_sample_clock() {
    // At these rates every integral second is a multiple of four frames.
    for rate in [44100, 48000, 96000, 192000, 384000] {
        for kind in [K12, Vu, Din, Bbc] {
            let mut m = meter(rate, 1, kind, 133);
            m.process_interleaved(&[0.8; 64]).unwrap();
            m.advance_idle(Duration::from_secs(u64::MAX));
            assert_eq!(m.read(0).unwrap().level_dbfs, None);
            let mut reference = meter(rate, 1, kind, 133);
            for block in [&[1.][..], &[0.; 3][..], &[0.2; 64][..]] {
                m.process_interleaved(block).unwrap();
                reference.process_interleaved(block).unwrap();
                let expected = reference.read(0).unwrap();
                assert_eq!(m.read(0).unwrap(), expected, "{rate} Hz {kind:?}");
            }
        }
    }
}

#[test]
fn all_channels_expire_on_the_same_hold_boundary_and_resume_cleanly() {
    let mut pcm = vec![0.; 64 * 1025];
    for frame in pcm.as_chunks_mut::<64>().0 {
        for (c, x) in frame.iter_mut().enumerate() {
            *x = -(c as f32 + 1.) / 64.;
        }
    }
    for rate in [44100, 96000, 192000] {
        for kind in [Peak, K20, Vu, Din, Bbc] {
            let mut m = meter(rate, 64, kind, 133);
            m.process_interleaved(&pcm).unwrap();
            let mut initial = [MeterReading::default(); 64];
            m.read_all(&mut initial).unwrap();
            m.advance_idle(Duration::from_nanos(49_999_999));
            let mut before = [MeterReading::default(); 64];
            m.read_all(&mut before).unwrap();
            m.advance_idle(Duration::from_nanos(1));
            for (c, &row) in initial.iter().enumerate() {
                let expected = (c as f32 + 1.) / 64.;
                assert_eq!(
                    (row.sample_peak, row.rms, row.max_sample_peak),
                    (expected, expected, expected)
                );
                assert_eq!(before[c].held_dbfs.is_some(), kind != K20);
                let current = m.read(c).unwrap();
                assert_eq!(current.held_dbfs, None);
                assert_eq!(
                    (current.frames, current.sample_peak, current.rms),
                    (0, 0., 0.)
                );
                let drop = row.peak_dbfs.unwrap() - current.peak_dbfs.unwrap();
                assert!(
                    (drop - 0.665).abs() < 0.00001,
                    "{rate} Hz, channel {c} {kind:?}"
                );
            }
            m.reset_max_channel(17).unwrap();
            m.advance_idle(Duration::MAX);
            m.process_silence(64).unwrap();
            for (c, row) in initial.iter().enumerate() {
                let current = m.read(c).unwrap();
                assert_eq!(current.frames, 64);
                assert!(current.level_dbfs.is_none() && current.peak_dbfs.is_none());
                assert_eq!(
                    current.max_sample_peak,
                    if c == 17 { 0. } else { row.max_sample_peak }
                );
            }
        }
    }
}
