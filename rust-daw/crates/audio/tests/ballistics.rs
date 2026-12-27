// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::ballistics::{
    MeterBank,
    MeterError::*,
    MeterKind::{self, *},
    MeterReading, MeterSettings, MidiActivity,
};
use std::f64::consts::TAU;
use std::time::Duration;

#[path = "support/realtime.rs"]
mod realtime;

const KINDS: [MeterKind; 11] = [Peak, Peak0, Rms, K20, K14, K12, Vu, Din, Nordic, Bbc, Ebu];

fn settings(kind: MeterKind) -> MeterSettings {
    MeterSettings {
        kind,
        ..MeterSettings::default()
    }
}

fn mono(rate: u32, kind: MeterKind) -> MeterBank {
    MeterBank::new(rate, 1, settings(kind)).unwrap()
}

fn tone(rate: u32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (0.1 * (TAU * 1000.0 * i as f64 / f64::from(rate)).sin()) as f32)
        .collect()
}

#[test]
fn raw_peak_rms_and_read_intervals_are_independent_per_channel() {
    let mut bank = MeterBank::new(48000, 2, settings(Peak)).unwrap();
    let mut row = [MeterReading::default(); 2];
    bank.read_all(&mut row).unwrap();
    assert_eq!(row, [MeterReading::default(); 2]);
    bank.process_planar(&[&[0.0, -0.5], &[1.0, -1.0]]).unwrap();
    let a = bank.read(0).unwrap();
    assert_eq!(a.frames, 2);
    assert_eq!(a.sample_peak, 0.5);
    assert_eq!(a.rms, 0.125_f32.sqrt());
    assert_eq!(a.level_dbfs, a.peak_dbfs);
    assert_eq!(bank.read(0), Ok(a));
    bank.process_interleaved(&[0.25, -1.25, -0.125, 0.5])
        .unwrap();
    bank.read_all(&mut row).unwrap();
    assert_eq!(row[0].frames, 2);
    assert_eq!(row[0].sample_peak, 0.25);
    assert_eq!(row[0].max_sample_peak, 0.5);
    assert_eq!(row[1].frames, 4);
    assert_eq!(row[1].sample_peak, 1.25);
    assert_eq!(row[1].rms, ((2.0_f32 + 1.25 * 1.25 + 0.25) / 4.0).sqrt());
    assert!(row[1].max_peak_dbfs.unwrap() > 0.0);
    // Exact peak is not clipped by the digital display's +40 dB cap.
    bank.process_interleaved(&[-200.0, f32::MAX]).unwrap();
    bank.read_all(&mut row).unwrap();
    assert_eq!(row[0].sample_peak, 200.0);
    assert_eq!(row[0].peak_dbfs, Some(40.0));
    assert!(row[0].max_peak_dbfs.unwrap() > 40.0);
    assert_eq!(row[1].sample_peak, f32::MAX);
    assert_eq!(row[1].rms, f32::MAX);
    assert!(row[1].max_peak_dbfs.unwrap().is_finite());
}

#[test]
fn calibration_and_detector_aliases_follow_the_strip_modes() {
    let signal = tone(48000, 480);
    let mut levels = Vec::new();
    for kind in KINDS {
        let mut m = mono(48000, kind);
        for _ in 0..200 {
            m.process_interleaved(&signal).unwrap();
            m.read(0).unwrap();
        }
        m.process_interleaved(&signal).unwrap();
        let r = m.read(0).unwrap();
        assert!((r.rms - 0.1 / 2.0_f32.sqrt()).abs() < 1e-7);
        assert!(r.sample_peak == 0.1 && r.peak_dbfs == Some(-20.0));
        let level = r.level_dbfs.unwrap();
        println!("{kind:?} {level:.6} dBFS");
        assert!((level + 20.0).abs() < 0.3);
        assert_eq!(r.held_dbfs.is_none(), matches!(kind, Rms | K12 | K14 | K20));
        levels.push(level);
    }
    for (a, b) in [(0, 1), (2, 3), (2, 4), (2, 5), (7, 8), (9, 10)] {
        assert_eq!(levels[a], levels[b]);
    }
}

#[test]
fn digital_peak_short_integration_and_release_off_do_not_latch() {
    let mut m = mono(48000, Peak);
    m.set_settings(MeterSettings {
        hold_ms: 0,
        falloff_tenths: 0,
        ..settings(Peak)
    });
    m.process_interleaved(&[1.0; 64]).unwrap();
    assert_eq!(m.read(0).unwrap().peak_dbfs, Some(0.0));
    for _ in 0..15 {
        m.process_interleaved(&[0.0; 64]).unwrap();
        assert_eq!(m.read(0).unwrap().peak_dbfs, Some(0.0));
    }
    m.process_interleaved(&[0.0; 64]).unwrap();
    let silent = m.read(0).unwrap();
    assert_eq!(silent.peak_dbfs, None);
    assert_eq!(silent.held_dbfs, None);
    assert_eq!(silent.max_peak_dbfs, Some(0.0));
    m.process_interleaved(&[-1.0; 64]).unwrap();
    m.process_silence(64).unwrap();
    assert_eq!(m.read(0).unwrap().level_dbfs, None);
    m.process_interleaved(&[1.0; 64]).unwrap();
    m.advance_idle(Duration::from_millis(1));
    assert_eq!(m.read(0).unwrap().level_dbfs, None);
}

#[test]
fn holds_are_timed_in_samples_and_resets_are_scoped() {
    let mut bank = MeterBank::new(
        8000,
        2,
        MeterSettings {
            kind: Peak0,
            hold_ms: 100,
            falloff_tenths: 0,
        },
    )
    .unwrap();
    bank.process_interleaved(&[-1.0, 0.5]).unwrap();
    bank.process_silence(799).unwrap();
    assert_eq!(bank.read(0).unwrap().held_dbfs, Some(0.0));
    bank.reset_hold_channel(0).unwrap();
    assert_eq!(bank.read(0).unwrap().held_dbfs, None);
    assert!(bank.read(1).unwrap().held_dbfs.is_some());
    bank.process_silence(1).unwrap();
    assert_eq!(bank.read(1).unwrap().held_dbfs, None);

    bank.process_interleaved(&[-1.5, 0.75]).unwrap();
    bank.reset_max_channel(0).unwrap();
    assert_eq!(bank.read(0).unwrap(), MeterReading::default());
    assert_eq!(bank.read(1).unwrap().max_sample_peak, 0.75);
    bank.reset_hold();
    assert_eq!(bank.read(1).unwrap().held_dbfs, None);
    bank.reset_max();
    assert_eq!(bank.read(1).unwrap(), MeterReading::default());

    bank.set_settings(settings(Bbc));
    bank.process_planar(&[&[0.25; 512], &[-0.5; 512]]).unwrap();
    bank.reset_channel(1).unwrap();
    assert_eq!(bank.read(1).unwrap(), MeterReading::default());
    assert!(bank.read(0).unwrap().level_dbfs.is_some());
    bank.reset();
    assert_eq!(bank.read(0).unwrap(), MeterReading::default());
    bank.process_silence(4096).unwrap();
    assert_eq!(bank.read(0).unwrap().level_dbfs, None);
}

#[test]
fn settings_switch_clears_the_selected_detector_without_stale_peaks() {
    let mut m = mono(44100, Peak);
    m.process_interleaved(&[-1.4; 512]).unwrap();
    for kind in [Rms, K20, K14, K12, Bbc, Nordic, Vu, Din, Ebu] {
        m.set_settings(settings(kind));
        assert_eq!(m.settings(), settings(kind));
        let fresh = m.read(0).unwrap();
        assert_eq!(fresh.level_dbfs, None);
        assert_eq!(fresh.held_dbfs, None);
        assert_eq!(fresh.max_sample_peak, 1.4);
        m.process_interleaved(&[0.1; 512]).unwrap();
        let active = m.read(0).unwrap();
        assert!(active.level_dbfs.is_some());
        m.set_settings(settings(kind));
        assert_eq!(m.read(0).unwrap(), active);
    }
}

#[test]
fn partial_four_sample_groups_keep_the_impulse_and_reset_forgets_it() {
    for kind in [Rms, Vu, Nordic, Ebu] {
        for split in [1, 2, 3] {
            let mut reference = mono(96000, kind);
            let mut fragmented = mono(96000, kind);
            let mut input = [0.0; 128];
            input[63 + split] = -1.25;
            reference.process_interleaved(&input).unwrap();
            fragmented
                .process_interleaved(&input[..64 + split])
                .unwrap();
            fragmented
                .process_interleaved(&input[64 + split..])
                .unwrap();
            let a = reference.read(0).unwrap();
            let b = fragmented.read(0).unwrap();
            assert_eq!(a.sample_peak, b.sample_peak);
            assert_eq!(a.rms, b.rms);
            assert!(a.level_dbfs.is_some());
            assert!(
                (a.level_dbfs.unwrap() - b.level_dbfs.unwrap()).abs() < 0.0002,
                "{kind:?} {split} {a:?} {b:?}"
            );
            fragmented.process_interleaved(&[1.0; 3]).unwrap();
            fragmented.reset_channel(0).unwrap();
            fragmented.process_silence(32).unwrap();
            assert_eq!(fragmented.read(0).unwrap().level_dbfs, None);
        }
    }
}

#[test]
fn cold_silence_and_long_release_have_no_persistent_readout() {
    for kind in KINDS {
        let mut meter = mono(8000, kind);
        meter.process_silence(4000).unwrap();
        assert_eq!(meter.read(0).unwrap().level_dbfs, None);
        meter.process_interleaved(&tone(8000, 8000)).unwrap();
        assert!(meter.read(0).unwrap().level_dbfs.is_some());
        for _ in 0..200 {
            meter.process_silence(800).unwrap();
            meter.read(0).unwrap();
        }
        let r = meter.read(0).unwrap();
        assert!(
            r.level_dbfs.is_none() && r.peak_dbfs.is_none() && r.held_dbfs.is_none(),
            "{kind:?} {r:?}"
        );
        assert_eq!(r.max_sample_peak, 0.1);
    }
    // Repeated tiny blocks at the highest rate must not integrate the
    // anti-denormal guards into a visible phantom reading.
    let mut bbc = mono(384000, Bbc);
    for _ in 0..200000 {
        bbc.process_silence(1).unwrap();
    }
    assert_eq!(bbc.read(0).unwrap().level_dbfs, None);
}

#[test]
fn idle_decay_matches_clocked_zero_input_and_drops_stale_intervals() {
    let mut max_error = [0.0_f32; 4];
    for rate in [48000_u32, 192000] {
        let signal = tone(rate, rate as usize + 3);
        for (index, kind) in [K12, Vu, Din, Bbc].into_iter().enumerate() {
            for ms in [1, 80, 300, 1000, 4000] {
                let mut fast = mono(rate, kind);
                let mut clocked = mono(rate, kind);
                for m in [&mut fast, &mut clocked] {
                    m.process_interleaved(&signal).unwrap();
                }
                let frames = rate as usize * ms / 1000;
                // The normal indicators retain maxima until a read, so
                // isolate the last completed group to compare endpoints.
                clocked.process_silence(frames - 4).unwrap();
                clocked.read(0).unwrap();
                clocked.process_silence(4).unwrap();
                let a = clocked.read(0).unwrap();
                fast.advance_idle(Duration::from_millis(ms as u64));
                let b = fast.read(0).unwrap();
                assert_eq!(b.frames, 0);
                assert_eq!(b.rms, 0.0);
                assert_eq!(b.sample_peak, 0.0);
                assert_eq!(b.max_sample_peak, 0.1);
                assert!((a.peak_dbfs.unwrap() - b.peak_dbfs.unwrap()).abs() < 0.0001);
                let linear = |db: Option<f32>| db.map_or(0.0, |v| 10.0_f32.powf(v / 20.0));
                let error = (linear(a.level_dbfs) - linear(b.level_dbfs)).abs();
                max_error[index] = max_error[index].max(error);
                assert!(error < 0.0001, "{rate} Hz, {kind:?}, {ms} ms: {a:?} {b:?}");
            }
        }
    }
    println!("Idle decay max absolute amplitude errors K, VU, IEC I, IEC II: {max_error:?}");
}

#[test]
fn abrupt_stop_uses_elapsed_time_and_never_resurrects_pre_stop_audio() {
    for kind in KINDS {
        let mut m = mono(44100, kind);
        m.set_settings(MeterSettings {
            hold_ms: 1600,
            falloff_tenths: 66,
            kind,
        });
        m.process_interleaved(&[-1.0; 4096]).unwrap();
        m.advance_idle(Duration::from_secs(1));
        let one = m.read(0).unwrap();
        assert_eq!(one.frames, 0);
        assert!((one.peak_dbfs.unwrap() + 6.6).abs() < 0.0001);
        assert_eq!(
            one.held_dbfs.is_none(),
            matches!(kind, Rms | K12 | K14 | K20)
        );
        m.advance_idle(Duration::from_millis(600));
        assert_eq!(m.read(0).unwrap().held_dbfs, None);
        m.advance_idle(Duration::from_secs(60));
        let off = m.read(0).unwrap();
        assert_eq!(off.peak_dbfs, None);
        assert_eq!(off.level_dbfs, None);
        assert_eq!(off.max_peak_dbfs, Some(0.0));
        m.advance_idle(Duration::MAX);
        assert_eq!(m.read(0).unwrap(), off);
        m.process_silence(64).unwrap();
        assert_eq!(m.read(0).unwrap().level_dbfs, None);
    }
    let mut m = mono(8000, Peak);
    m.process_interleaved(&[1.0]).unwrap();
    m.advance_idle(Duration::from_nanos(124999));
    assert_eq!(m.read(0).unwrap().frames, 1);
    m.advance_idle(Duration::from_nanos(1));
    assert_eq!(m.read(0).unwrap().frames, 0);
}

#[test]
fn invalid_pcm_and_layout_changes_are_atomic() {
    assert!(matches!(
        MeterBank::new(8000, 0, settings(Vu)),
        Err(InvalidChannelCount)
    ));
    assert!(matches!(
        MeterBank::new(8000, 65, settings(Vu)),
        Err(InvalidChannelCount)
    ));
    assert!(matches!(
        MeterBank::new(0, 2, settings(Vu)),
        Err(InvalidRate)
    ));
    let mut m = MeterBank::new(48000, 2, settings(Vu)).unwrap();
    m.process_interleaved(&[-0.25; 128]).unwrap();
    let mut original = [MeterReading::default(); 2];
    m.read_all(&mut original).unwrap();
    assert_eq!(m.process_planar(&[&[], &[0.0]]), Err(BlockShape));
    assert_eq!(m.process_planar(&[]), Err(BlockShape));
    assert_eq!(m.process_interleaved(&[0.0]), Err(BlockShape));
    assert_eq!(
        m.process_interleaved(&[0.0, 1.0, -1.0, f32::NAN]),
        Err(NonFiniteSample {
            frame: 1,
            channel: 1
        })
    );
    assert_eq!(
        m.process_planar(&[&[0.0], &[f32::INFINITY]]),
        Err(NonFiniteSample {
            frame: 0,
            channel: 1
        })
    );
    assert_eq!(m.read(2), Err(InvalidChannel));
    assert_eq!(m.read_all(&mut [MeterReading::default()]), Err(BlockShape));
    assert_eq!(m.reset_max_channel(5), Err(InvalidChannel));
    m.process_silence(0).unwrap();
    let mut current = [MeterReading::default(); 2];
    m.read_all(&mut current).unwrap();
    assert_eq!(current, original);
}

#[test]
fn midi_preserves_event_order_velocity_and_port_capacity() {
    let mut m = MidiActivity::new(48000, 133).unwrap();
    let cc = &[0xb1, 7, 42][..];
    let note = &[0x9a, 42, 64][..];
    let off = &[0x8f, 42, 0][..];
    let muted = &[0x9f, 42, 0][..];
    let velocity = 64.0_f32 / 127.0;
    assert_eq!(
        m.process(64, 128, &[note, cc, off]).unwrap(),
        velocity + 2.0 / 128.0
    );
    m.reset();
    assert_eq!(m.process(64, 128, &[cc, off, note]).unwrap(), velocity);
    let first = m.read();
    assert_eq!(m.process(64, 0, &[note]), Err(InvalidMidiCapacity));
    for bad in [
        &[][..],
        &[0x7f],
        &[0x90],
        &[0x9a, 128, 64],
        &[0x96, 60, 145],
    ] {
        assert_eq!(
            m.process(64, 128, &[cc, bad]),
            Err(InvalidMidiEvent { index: 1 })
        );
        assert_eq!(m.read(), first);
    }
    m.reset();
    assert_eq!(m.process(64, 128, &[muted]).unwrap(), 0.0);
    assert_eq!(m.process(64, 128, &[&[0x90, 60, 127], cc]).unwrap(), 1.0);
    let decayed = m.process(512, 128, &[]).unwrap();
    assert!(decayed > 0.0 && decayed < 1.0);
    m.set_falloff(0);
    assert_eq!(m.process(64, 128, &[]).unwrap(), 0.0);
    assert_eq!(m.process(64, 128, &[off]).unwrap(), 1.0 / 128.0);
    m.advance_idle(Duration::from_millis(1));
    assert_eq!(m.read(), 0.0);
}

#[test]
fn midi_idle_fades_without_callbacks() {
    let mut fast = MidiActivity::new(48000, 66).unwrap();
    let mut stepped = MidiActivity::new(48000, 66).unwrap();
    for m in [&mut fast, &mut stepped] {
        m.process(64, 256, &[&[0x91, 66, 100]]).unwrap();
    }
    fast.advance_idle(Duration::from_secs(2));
    for _ in 0..1500 {
        stepped.process(64, 256, &[]).unwrap();
    }
    assert!((stepped.read() - fast.read()).abs() < 0.0001);
    fast.advance_idle(Duration::MAX);
    assert_eq!(fast.read(), 0.0);
}

#[test]
fn sub_ulp_steps_do_not_freeze_slow_audio_or_midi_release() {
    let mut m = mono(384000, Peak);
    m.set_settings(MeterSettings {
        falloff_tenths: 1,
        ..settings(Peak)
    });
    m.process_interleaved(&[0.1]).unwrap();
    let mut midi = MidiActivity::new(384000, 1).unwrap();
    midi.process(1, 128, &[&[0x90, 60, 127]]).unwrap();
    for _ in 0..3840 {
        m.process_silence(1).unwrap();
        midi.process(1, 128, &[]).unwrap();
    }
    let peak = m.read(0).unwrap().peak_dbfs.unwrap();
    assert!((peak + 20.001).abs() < 0.000002);
    assert!((midi.read() - 0.999955).abs() < 0.000001);
}

fn callback_probe() {
    let mut bank = MeterBank::new(48000, 2, settings(Peak)).unwrap();
    let signal = tone(48000, 4096);
    let mut readings = [MeterReading::default(); 2];
    let mut midi = MidiActivity::new(48000, 133).unwrap();
    let operations = realtime::measure(|| {
        for kind in KINDS {
            bank.set_settings(settings(kind));
            for n in [64, 128, 256, 512, 1024, 2048, 4096] {
                let block = &signal[..n];
                bank.process_planar(&[block, block]).unwrap();
                bank.read_all(&mut readings).unwrap();
                std::hint::black_box(readings);
                bank.process_interleaved(block).unwrap();
                bank.process_silence(n).unwrap();
                bank.read(1).unwrap();
                bank.advance_idle(Duration::from_secs(60));
                bank.reset_max_channel(0).unwrap();
                bank.reset_channel(1).unwrap();
                bank.reset_hold();
                bank.reset_max();
                bank.reset();
                midi.process(n, 256, &[&[0x90, 40, 100], &[0x80, 40, 0]])
                    .unwrap();
                std::hint::black_box(midi.read());
                midi.advance_idle(Duration::from_secs(3));
                midi.reset();
            }
        }
    });
    assert_eq!(operations, 0);
}

#[test]
fn callback_has_no_allocations_reallocations_or_deallocations() {
    callback_probe();
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "Linux with strace and tracing of a new child process allowed"]
fn callback_has_no_futex_calls() {
    use std::io::Write;
    use std::process::Command;

    const CHILD: &str = "RADOUR_BALLISTICS_PROBE";
    if std::env::var_os(CHILD).is_some() {
        let mut output = std::io::stdout().lock();
        output.write_all(b"ballistics-enter\n").unwrap();
        callback_probe();
        output.write_all(b"ballistics-leave\n").unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("calls");
    let result = Command::new("strace")
        .args(["-qq", "-f", "-e", "trace=futex,write", "-o"])
        .arg(&trace)
        .arg(std::env::current_exe().unwrap())
        .env(CHILD, "1")
        .args([
            "--ignored",
            "--exact",
            "callback_has_no_futex_calls",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let calls = std::fs::read_to_string(trace).unwrap();
    let mut lines = calls.lines();
    let start = lines
        .find(|line| line.contains("ballistics-enter"))
        .unwrap();
    let callback = start.split_whitespace().next().unwrap();
    for line in lines {
        if line.split_whitespace().next() != Some(callback) {
            continue;
        }
        if line.contains("ballistics-leave") {
            return;
        }
        assert!(!line.contains("futex("), "{line}");
    }
    panic!("no completion marker on callback thread");
}
