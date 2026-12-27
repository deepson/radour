// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-03. Reference time comes from the sum of all elapsed nanoseconds
//! and submitted PCM frames, without rounding per tick or per callback.
use daw_lab_audio::ballistics::{
    MeterBank,
    MeterKind::{self, *},
    MeterReading, MeterSettings, MidiActivity,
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
            assert!(error.is_finite());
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

#[test]
fn empty_callbacks_do_not_spend_time_or_clear_pending_readings() {
    let mut m = meter(192000, 2, Vu, 133);
    m.process_planar(&[&[0.4; 512], &[0.2; 512]]).unwrap();
    let read = m.read(0).unwrap();
    for _ in 0..100_000 {
        m.process_interleaved(&[]).unwrap();
        m.process_silence(0).unwrap();
        m.process_planar(&[&[], &[]]).unwrap();
        m.advance_idle(Duration::ZERO);
    }
    assert_eq!(m.read(0).unwrap(), read);
    let pending = m.read(1).unwrap();
    assert_eq!(pending.frames, 512);
    assert_eq!((pending.sample_peak, pending.rms), (0.2, 0.2));
    assert_eq!(pending.held_dbfs, pending.level_dbfs);
    assert!(pending.held_dbfs.is_some());
}

#[test]
fn one_minute_of_silent_callbacks_preserves_slow_release_precision() {
    for rate in [96000, 192000] {
        let mut m = meter(rate, 1, Peak, 1);
        m.process_interleaved(&[0.01]).unwrap();
        let mut rounded = m.read(0).unwrap().peak_dbfs.unwrap();
        let blocks = rate * 60 / 64;
        for _ in 0..blocks {
            m.process_silence(64).unwrap();
            rounded -= 0.1 * 64. / rate as f32;
        }
        let row = m.read(0).unwrap();
        let measured = row.peak_dbfs.unwrap();
        println!(
            "{rate} Hz, {blocks} blocks, -46 dBFS expected, {measured} measured, {rounded} with f32 steps"
        );
        assert_eq!(row.frames, u64::from(rate) * 60);
        assert_eq!((row.sample_peak, row.rms), (0., 0.));
        assert_eq!(row.max_sample_peak, 0.01);
        assert!((measured + 46.).abs() < 0.00001);
        assert!((rounded + 46.).abs() > 0.1);
    }
}

#[test]
fn midi_release_on_tiny_or_slow_blocks_follows_the_discrete_envelope() {
    for rate in [96000, 192000] {
        for (size, speed, seconds) in [(1, 66, 1), (1, 133, 1), (64, 1, 60)] {
            let mut midi = MidiActivity::new(rate, speed).unwrap();
            midi.process(size, 256, &[&[0x90, 60, 127]]).unwrap();
            let mut expected = 1_f64;
            let drop = 0.045 * f64::from(speed) * size as f64 / (10. * f64::from(rate));
            for _ in 0..rate as usize * seconds / size {
                midi.process(size, 256, &[]).unwrap();
                expected -= expected.sqrt() * drop;
            }
            let error = (f64::from(midi.read()) - expected).abs();
            println!("{rate} Hz, {size} frames, {speed} tenths, MIDI envelope error {error:.9}");
            assert!(
                error < 0.0000001,
                "{rate} Hz, {size} frames, {speed} tenths, {error}"
            );
        }
    }
}
