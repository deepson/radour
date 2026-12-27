// SPDX-License-Identifier: GPL-3.0-or-later
//! MIX-AMP. Run the external cross-check via tools/lab/perf/fader_vectors.py.
#[path = "../src/fader.rs"]
mod fader;
#[path = "support/realtime.rs"]
mod realtime;

use fader::{Fader, FaderError::*};
use std::path::{Path, PathBuf};

#[derive(Default, Debug)]
struct Comparison {
    blocks: usize,
    samples: usize,
    different: usize,
    state_different: usize,
    max_pcm_error: f32,
    max_state_error: f32,
}

fn next<const N: usize>(data: &mut &[u8]) -> [u8; N] {
    let (word, rest) = data.split_first_chunk().unwrap();
    *data = rest;
    *word
}

fn vector(data: &mut &[u8], frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|_| f32::from_ne_bytes(next(data)))
        .collect()
}

#[test]
#[ignore = "requires synthetic vectors from the Waf libardour, see tools/lab/perf/fader_vectors.py"]
fn compare_with_native_amp() {
    let root = PathBuf::from(std::env::var_os("RADOUR_FADER_VECTORS").unwrap());
    for rate in [44100, 48000, 96000, 192000] {
        let stage = Fader::new(rate, 0.).unwrap();
        compare_mode(&root, rate, stage.clone());
        compare_mode(&root, rate, stage.with_ftz_daz());
    }
}

fn compare_mode<const FLUSH: bool>(root: &Path, rate: u32, mut amp: Fader<FLUSH>) {
    let name = if FLUSH { "flush.bin" } else { "ieee.bin" };
    let contents = std::fs::read(root.join(rate.to_string()).join(name)).unwrap();
    let mut data = contents.as_slice();
    let mut counts = [[0_usize; 3]; 2];
    let mut stats = Comparison::default();
    while !data.is_empty() {
        let count = u32::from_ne_bytes(next(&mut data)) as usize;
        let frames = u32::from_ne_bytes(next(&mut data)) as usize;
        let flags = u32::from_ne_bytes(next(&mut data));
        let start = i64::from_ne_bytes(next(&mut data));
        let initial = f32::from_ne_bytes(next(&mut data));
        let target = f32::from_ne_bytes(next(&mut data));
        assert!((1..=64).contains(&count) && (1..=8192).contains(&frames));
        let (reset, auto, silent, trim) = (
            flags & 1 != 0,
            flags & 2 != 0,
            flags & 4 != 0,
            flags & 8 != 0,
        );
        let mode = if auto {
            2
        } else {
            usize::from(initial != target)
        };
        counts[usize::from(trim)][mode] += 1;
        let curve = vector(&mut data, if auto { frames } else { 0 });
        let mut pcm = vector(&mut data, frames * count);
        let expected_gain = f32::from_ne_bytes(next(&mut data));
        let expected = vector(&mut data, frames * count);
        if reset {
            amp.reset(initial).unwrap();
        }
        if silent {
            assert!(pcm.iter().all(|&x| x == 0.));
            let mut skip = amp.clone();
            if auto {
                skip.advance_silence_automated(start, &curve).unwrap();
            } else {
                skip.advance_silence(frames, target).unwrap();
            }
            assert_eq!(skip.current_gain().to_bits(), expected_gain.to_bits());
        }
        let mut channels: Vec<_> = pcm.chunks_exact_mut(frames).collect();
        if auto {
            amp.process_automated(&mut channels, start, &curve).unwrap();
        } else {
            amp.process(&mut channels, target).unwrap();
        }
        stats.blocks += 1;
        stats.samples += pcm.len();
        let gain_error = (amp.current_gain() - expected_gain).abs();
        assert!(gain_error.is_finite());
        stats.max_state_error = stats.max_state_error.max(gain_error);
        if amp.current_gain().to_bits() != expected_gain.to_bits() {
            stats.state_different += 1;
        }
        if amp.current_gain().to_bits() != expected_gain.to_bits() && stats.state_different <= 3 {
            eprintln!(
                "{rate} state block {} start {start} n={frames} flags={flags} initial={initial} target={target} Rust={} Waf={expected_gain}",
                stats.blocks,
                amp.current_gain()
            );
        }
        for (i, (&a, &b)) in pcm.iter().zip(&expected).enumerate() {
            if a.to_bits() != b.to_bits() {
                if stats.different < 3 {
                    eprintln!(
                        "{rate} block {} start {start} n={frames} flags={flags} initial={initial} target={target} sample {i} Rust={a:?} Waf={b:?}",
                        stats.blocks
                    );
                }
                assert!(a.is_finite() && b.is_finite());
                stats.max_pcm_error = stats.max_pcm_error.max((a - b).abs());
                stats.different += 1;
            }
        }
    }
    println!(
        "{rate} Hz, {name}, fader and trim [static, changing, automated] {counts:?}, {stats:?}"
    );
    assert!(counts.iter().flatten().all(|&x| x > 0));
    assert_eq!(stats.different, 0);
    assert_eq!(stats.state_different, 0);
    assert_eq!(stats.max_state_error, 0.);
}

#[test]
fn static_gain_trim_and_mute_preserve_native_rounding() {
    let pcm = [-1.45, -1.0, -0.0, 0.0, 0.125, 1.0, 1.109, 2.71];
    for gain in [0., 1e-8, 1e-7, 0.5, 1., 1.95, -0.93] {
        let mut fader = Fader::new(48000, gain).unwrap();
        let mut output = pcm;
        fader.process(&mut [&mut output], gain).unwrap();
        for (src, got) in pcm.iter().zip(output) {
            let expected = if gain.abs() < 1e-7 { 0. } else { src * gain };
            assert_eq!(got.to_bits(), expected.to_bits());
        }
        assert_eq!(fader.current_gain(), gain);
    }
    let mut output = pcm;
    let (t, g) = (0.717, 1.733);
    Fader::new(48000, t)
        .unwrap()
        .process(&mut [&mut output], t)
        .unwrap();
    Fader::new(48000, g)
        .unwrap()
        .process(&mut [&mut output], g)
        .unwrap();
    assert_eq!(output, pcm.map(|x| (x * t) * g));
    assert_ne!(output, pcm.map(|x| x * (t * g)));
}

#[test]
fn processing_allocates_nothing_on_the_callback_thread() {
    let amp = Fader::new(48000, 0.25).unwrap();
    no_allocations(amp.clone());
    no_allocations(amp.with_ftz_daz());
}

fn no_allocations<const FLUSH: bool>(mut amp: Fader<FLUSH>) {
    let mut left = [1.; 4096];
    let mut right = [-1.; 4096];
    let curve = [0.4; 4096];
    assert_eq!(
        realtime::measure(|| {
            for size in [1, 2, 3, 5, 16, 63, 128, 512, 2048, 4096] {
                let mut channels = [&mut left[..size], &mut right[..size]];
                amp.reset(0.25).unwrap();
                amp.process(&mut channels, 0.25).unwrap();
                amp.process(&mut channels, 0.).unwrap();
                amp.process_automated(&mut channels, 0, &curve[..size])
                    .unwrap();
                amp.advance_silence_automated(size as i64, &curve[..size])
                    .unwrap();
                amp.advance_silence(size, 0.).unwrap();
                assert_eq!(amp.process(&mut channels, f32::NAN), Err(InvalidGain));
                std::hint::black_box(&channels);
                std::hint::black_box(amp.current_gain());
            }
        }),
        0
    );
}

#[test]
fn subnormal_treatment_is_local_and_unity_bypasses_preserve_bits() {
    let largest = f32::MIN_POSITIVE.next_down();
    let smallest = f32::from_bits(1);
    let mut normal = Fader::new(48000, 10.).unwrap();
    let mut flush = normal.clone().with_ftz_daz();
    let mut a = [largest, -largest, smallest, -smallest];
    let mut b = a;
    flush.process(&mut [&mut b], 10.).unwrap();
    normal.process(&mut [&mut a], 10.).unwrap();
    assert_eq!(
        a,
        [
            largest * 10.,
            -largest * 10.,
            smallest * 10.,
            -smallest * 10.
        ]
    );
    assert_eq!(b.map(f32::to_bits), [0., -0., 0., -0.].map(f32::to_bits));

    // Multiplying two normal values can also produce a subnormal result.
    let mut quiet = [-f32::MIN_POSITIVE];
    flush.reset(0.5).unwrap();
    flush.process(&mut [&mut quiet], 0.5).unwrap();
    assert_eq!(quiet[0].to_bits(), (-0_f32).to_bits());

    // A unity scalar bypass performs no operation, but a unity curve
    // still multiplies the signal in Ardour's automation path.
    let mut signed = [-smallest];
    flush.reset(1.).unwrap();
    flush.process(&mut [&mut signed], 1.).unwrap();
    assert_eq!(signed[0].to_bits(), (-smallest).to_bits());
    flush
        .process_automated(&mut [&mut signed], 0, &[1.])
        .unwrap();
    assert_eq!(signed[0].to_bits(), (-0_f32).to_bits());
}

#[test]
fn the_threshold_is_double_and_manual_gain_rounds_once_per_buffer() {
    // The representable values either side of the C++ double 1e-5.
    let below = 1e-5_f32;
    let above = below.next_up();
    for (initial, first) in [(below, 0.), (above, above)] {
        let mut fader = Fader::new(48000, initial).unwrap();
        let mut block = [1.; 3];
        fader.process(&mut [&mut block], 0.).unwrap();
        assert_eq!(block[0], first);
        assert_eq!(fader.current_gain(), 0.);
    }
    let mut fader = Fader::new(48000, 0.125).unwrap();
    let mut samples = [1.; 1024];
    fader.process(&mut [&mut samples], 1.5).unwrap();
    let pole = 1. - f64::from(156.825_f32 / 48000.);
    for (i, sample) in samples.iter().enumerate() {
        let expected = 1.5 - (1.5 - 0.125) * pole.powi(i as i32);
        assert_eq!(*sample, expected as f32);
    }
    let next = fader.current_gain();
    let mut after = [1.; 3];
    fader.process(&mut [&mut after], 0.25).unwrap();
    assert_eq!(after[0], next);
}

#[test]
fn automation_carries_across_contiguous_blocks_and_restarts_at_seeks() {
    let mut fader = Fader::new(48000, 0.4).unwrap();
    let mut first = [1.; 2];
    fader
        .process_automated(&mut [&mut first], -2, &[1., 0.])
        .unwrap();
    assert_eq!(first, [1., 1.]);
    let filtered = 1. - 156.825_f32 / 48000.;
    assert_eq!(fader.current_gain(), filtered);

    let mut sample = [1.];
    fader
        .process_automated(&mut [&mut sample], 0, &[0.25])
        .unwrap();
    assert_eq!(sample, [filtered]);
    for start in [-2, 0, 100000000000_i64, -40, 100] {
        let mut one = [1.];
        fader
            .process_automated(&mut [&mut one], start, &[0.25])
            .unwrap();
        assert_eq!(one, [0.25]);
    }
    // A nonempty manual block invalidates the automation cursor, even
    // when the next call happens to match the old end sample.
    fader.advance_silence(1, 0.25).unwrap();
    let mut tiny = [1.];
    fader
        .process_automated(&mut [&mut tiny], 101, &[1e-8])
        .unwrap();
    assert_eq!(tiny, [1e-8]);
    assert_eq!(fader.current_gain(), 0.);
    fader.reset(0.75).unwrap();
    let mut after = [1.];
    fader
        .process_automated(&mut [&mut after], 102, &[0.5])
        .unwrap();
    assert_eq!(after, [0.5]);
}

#[test]
fn known_silence_preserves_the_next_sample_and_filter_history() {
    for rate in [8000, 44100, 48000, 96000, 192000, 384000] {
        let mut rendered = Fader::new(rate, 1.).unwrap();
        let mut skipped = rendered.clone();
        let mut position = 0;
        for (index, n) in [1, 3, 5, 64, 127, 512, 2048, 8192, 65536]
            .into_iter()
            .enumerate()
        {
            let mut quiet = vec![0.; n];
            let mut goals = vec![0.; n];
            goals[0] = 1.25;
            goals[n - 1] = 0.75;
            if index % 3 == 0 {
                rendered.process(&mut [&mut quiet], 0.).unwrap();
                skipped.advance_silence(n, 0.).unwrap();
            } else {
                rendered
                    .process_automated(&mut [&mut quiet], position, &goals)
                    .unwrap();
                skipped.advance_silence_automated(position, &goals).unwrap();
            }
            position += n as i64;
            assert_eq!(rendered.current_gain(), skipped.current_gain());
            let mut a = [1.; 2];
            let mut b = a;
            rendered
                .process_automated(&mut [&mut a], position, &[1., 0.])
                .unwrap();
            skipped
                .process_automated(&mut [&mut b], position, &[1., 0.])
                .unwrap();
            position += 2;
            assert_eq!(a, b);
            assert_eq!(rendered.current_gain(), skipped.current_gain());
        }
        skipped.advance_silence(u32::MAX as usize, 0.).unwrap();
        assert_eq!(skipped.current_gain(), 0.);
    }
}

#[test]
fn invalid_pcm_gain_and_layout_leave_every_channel_and_the_cursor_intact() {
    assert_eq!(Fader::new(7999, 0.).unwrap_err(), InvalidSampleRate);
    assert_eq!(Fader::new(384001, 0.).unwrap_err(), InvalidSampleRate);
    assert_eq!(Fader::new(48000, f32::NAN).unwrap_err(), InvalidGain);
    let mut fader = Fader::new(48000, 0.).unwrap();
    fader.advance_silence_automated(19, &[0.5]).unwrap();
    let mut left = [1., 2.];
    let mut right = [-1., f32::INFINITY];
    assert_eq!(fader.reset(f32::NAN), Err(InvalidGain));
    assert_eq!(fader.process(&mut [], 1.), Err(NoChannels));
    assert_eq!(
        fader.process(&mut [&mut left], f32::NEG_INFINITY),
        Err(InvalidGain)
    );
    assert_eq!(
        fader.process(&mut [&mut left, &mut right[..1]], 1.),
        Err(ChannelLength { channel: 1 })
    );
    assert_eq!(
        fader.process(&mut [&mut left, &mut right], 0.),
        Err(NonFiniteSample {
            channel: 1,
            frame: 1
        })
    );
    assert_eq!(right, [-1., f32::INFINITY]);
    right[1] = f32::MAX;
    assert_eq!(
        fader.process(&mut [&mut left, &mut right], 2.),
        Err(InsufficientHeadroom {
            channel: 1,
            frame: 1
        })
    );
    assert_eq!(right, [-1., f32::MAX]);
    assert_eq!(
        fader.process_automated(&mut [&mut left], 20, &[0.125]),
        Err(AutomationLength)
    );
    assert_eq!(
        fader.process_automated(&mut [&mut left], 20, &[1., f32::NAN]),
        Err(InvalidAutomation { frame: 1 })
    );
    assert_eq!(
        fader.advance_silence_automated(20, &[f32::MAX, -f32::MAX]),
        Err(InvalidAutomation { frame: 1 })
    );
    assert_eq!(
        fader.advance_silence_automated(i64::MAX, &[1.]),
        Err(PositionOverflow)
    );
    #[cfg(target_pointer_width = "64")]
    assert_eq!(
        fader.advance_silence(1 + u32::MAX as usize, 1.),
        Err(FrameOverflow)
    );

    fader.process(&mut [&mut []], 1.).unwrap();
    fader
        .process_automated(&mut [&mut []], i64::MAX, &[])
        .unwrap();
    fader.advance_silence(0, 1.).unwrap();
    fader.advance_silence_automated(1, &[]).unwrap();
    assert_eq!(fader.current_gain(), 0.5);
    assert_eq!(left, [1., 2.]);
    fader
        .process_automated(&mut [&mut left], 20, &[0., 0.])
        .unwrap();
    assert_eq!(left[0], 0.5);
}
