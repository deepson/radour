// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::spectrum::{
    RTA_STEP, Rta, RtaSpeed::*, RtaWarp::*, SELECTION_BINS, SELECTION_SIZE as N, SelectionFft,
    SpectrumError::*, SpectrumReport,
};
use std::f64::consts::TAU;

#[path = "support/realtime.rs"]
mod realtime;

fn tone(rate: u32, hz: f64, amplitude: f64, len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (amplitude * (TAU * hz * i as f64 / f64::from(rate)).sin()) as f32)
        .collect()
}

fn analyze(rate: u32, samples: &[f32]) -> SpectrumReport {
    let mut fft = SelectionFft::new(rate, 1).unwrap();
    fft.push_interleaved(samples).unwrap();
    fft.finish().unwrap()
}

fn same_spectrum(a: &SpectrumReport, b: &SpectrumReport) {
    assert_eq!(a.rate, b.rate);
    assert_eq!(a.size, b.size);
    assert_eq!(a.windows, b.windows);
    assert_eq!(a.frames, b.frames);
    assert!(a.mean == b.mean && a.min == b.min && a.max == b.max);
    match (a.peak, b.peak) {
        (Some(a), Some(b)) => {
            assert_eq!(a.bin, b.bin);
            assert_eq!(a.hz, b.hz);
            assert!((a.dbfs - b.dbfs).abs() < 1e-10);
        }
        (None, None) => (),
        _ => panic!("missing peak"),
    }
}

#[test]
fn bin_centred_tones_have_absolute_levels_and_correct_frequency_axes() {
    for rate in [8000, 44100, 48000, 96000, 192000, 384000] {
        let hz = f64::from(rate) * 512.0 / N as f64;
        let r = analyze(rate, &tone(rate, hz, 0.25, N));
        assert_eq!((r.size, r.windows, r.frames), (16384, 1, 16384));
        assert_eq!(r.mean.len(), 8191);
        assert!(r.min == r.mean && r.mean == r.max);
        let peak = r.peak.unwrap();
        assert_eq!(peak.bin, 512);
        assert_eq!(peak.hz, hz);
        assert!((peak.dbfs - 20.0 * 0.25_f64.log10()).abs() < 1e-6);
        assert_eq!(r.mean[512], -120);
        assert_eq!(r.mean[511], -181);
        assert_eq!(r.mean[513], -181);
    }
    let r = analyze(48000, &tone(48000, 997.0, 1.25, 2 * N));
    let peak = r.peak.unwrap();
    assert!((peak.hz - 997.0).abs() <= 24000.0 / N as f64);
    assert!(peak.dbfs > 0.0 && peak.dbfs < 2.0);
}

#[test]
fn hann_edges_dc_short_inputs_and_digital_silence_are_explicit() {
    let mut empty = SelectionFft::new(48000, 1).unwrap();
    assert_eq!(empty.finalize().unwrap_err(), EmptyInput);
    for r in [analyze(48000, &[1.0]), analyze(48000, &vec![0.0; N + 17])] {
        assert_eq!(r.peak, None);
        assert!(r.mean.iter().all(|v| *v == -2000));
        assert!(r.min == r.mean && r.mean == r.max);
    }
    let dc = analyze(48000, &vec![0.25; N]);
    assert_eq!(dc.peak.unwrap().bin, 0);
    // The Ardour normalization doubles DC as well as interior frequencies.
    assert_eq!(dc.mean[0], -60);
    assert_eq!(dc.mean[1], -120);
    assert_eq!(dc.mean.len(), SELECTION_BINS);

    let mut tail = vec![0.0; N / 2 + 1];
    tail[N / 2] = -1.0;
    let r = analyze(48000, &tail);
    assert_eq!(r.windows, 1);
    assert_eq!(r.frames, N as u64 / 2 + 1);
    let impulse_db = 20.0 * (4.0 / N as f64).log10();
    assert!((r.peak.unwrap().dbfs - impulse_db).abs() < 1e-6);
    assert!(
        r.mean
            .iter()
            .all(|&x| x == (impulse_db * 10.0).round() as i16)
    );
}

#[test]
fn opposite_polarities_and_silent_channels_average_power_without_cancellation() {
    let a = tone(48000, 1500.0, 0.5, N);
    let b: Vec<_> = a.iter().map(|&x| -x).collect();
    let silent = vec![0.0; N];
    let mono = analyze(48000, &a);
    let mut fft = SelectionFft::new(48000, 2).unwrap();
    fft.push_planar(&[&a, &b]).unwrap();
    let both = fft.finalize().unwrap();
    assert_eq!(both.windows, 2);
    assert_eq!(both.peak, mono.peak);
    assert!(both.mean == mono.mean);
    fft.reset();
    fft.push_planar(&[&a, &silent]).unwrap();
    let with_silence = fft.finish().unwrap();
    assert_eq!(with_silence.min[512], -2000);
    assert_eq!(with_silence.max[512], -60);
    assert_eq!(with_silence.mean[512], -90);
    let loss = mono.peak.unwrap().dbfs - with_silence.peak.unwrap().dbfs;
    assert!((loss - 10.0 * 2.0_f64.log10()).abs() < 1e-10);
}

#[test]
fn channel_major_windows_match_arbitrary_mixed_pcm_chunks_and_separate_ranges() {
    let mut direct = SelectionFft::new(44100, 2).unwrap();
    let mut stream = SelectionFft::new(44100, 2).unwrap();
    let mut only_right = SelectionFft::for_channel(44100, 2, 1).unwrap();
    let mut right_direct = SelectionFft::for_channel(44100, 2, 1).unwrap();
    let mut right_mono = SelectionFft::new(44100, 1).unwrap();
    for len in [2 * N + 25, N / 3, N, 1] {
        let left = tone(44100, 640.0, 0.1, len);
        let right = tone(44100, 3011.0, 0.8, len);
        let input: Vec<_> = left
            .iter()
            .zip(&right)
            .flat_map(|(&a, &b)| [a, b])
            .collect();
        for (c, data) in [&left, &right].into_iter().enumerate() {
            for window in data.chunks(N) {
                direct.push_window(c as u16, window).unwrap();
                if c == 1 {
                    right_direct.push_window(1, window).unwrap();
                }
            }
        }
        let mut start = 0;
        for (i, n) in [1, 64, 7, 4096, 513, 319, 17322]
            .into_iter()
            .cycle()
            .enumerate()
        {
            let end = (start + n).min(len);
            if i % 2 == 0 {
                stream.push_interleaved(&input[start * 2..end * 2]).unwrap();
            } else {
                stream
                    .push_planar(&[&left[start..end], &right[start..end]])
                    .unwrap();
            }
            only_right
                .push_interleaved(&input[start * 2..end * 2])
                .unwrap();
            start = end;
            if end == len {
                break;
            }
        }
        right_mono.push_interleaved(&right).unwrap();
        for m in [
            &mut direct,
            &mut stream,
            &mut only_right,
            &mut right_direct,
            &mut right_mono,
        ] {
            m.end_range().unwrap();
        }
    }
    let result = direct.finalize().unwrap().clone();
    assert_eq!(result.windows, 12);
    assert_eq!(result.frames, (3 * N + 26 + N / 3) as u64);
    same_spectrum(&result, direct.finalize().unwrap());
    same_spectrum(&result, stream.finalize().unwrap());
    let right = right_mono.finish().unwrap();
    let selected = only_right.finish().unwrap();
    assert_eq!(selected.channel, Some(1));
    assert_eq!(selected.channels, 2);
    same_spectrum(&right, &selected);
    same_spectrum(&right, &right_direct.finish().unwrap());
    direct.reset();
    assert_eq!(direct.finalize().unwrap_err(), EmptyInput);
    direct.push_window(0, &[0.0]).unwrap();
    direct.push_window(1, &[0.0]).unwrap();
    let clean = direct.finish().unwrap();
    assert_eq!(clean.peak, None);
    assert_eq!(clean.windows, 2);
}

#[test]
fn rejected_inputs_and_incomplete_direct_ranges_preserve_state() {
    assert!(matches!(SelectionFft::new(0, 2), Err(InvalidRate)));
    assert!(matches!(
        SelectionFft::new(48000, 0),
        Err(InvalidChannelCount)
    ));
    assert!(matches!(
        SelectionFft::new(48000, 33),
        Err(InvalidChannelCount)
    ));
    assert!(matches!(
        SelectionFft::for_channel(48000, 2, 2),
        Err(InvalidChannel)
    ));
    let mut fft = SelectionFft::new(48000, 2).unwrap();
    let full = tone(48000, 1500.0, 0.25, N);
    assert_eq!(fft.push_window(1, &full), Err(WindowOrder));
    assert_eq!(fft.push_window(2, &full), Err(InvalidChannel));
    assert_eq!(fft.push_window(0, &[]), Err(BlockShape));
    assert_eq!(fft.push_window(0, &vec![0.0; N + 1]), Err(BlockShape));
    fft.push_window(0, &full).unwrap();
    fft.push_window(0, &full[..5]).unwrap();
    assert_eq!(fft.push_window(0, &full), Err(WindowOrder));
    assert_eq!(fft.push_planar(&[&full, &full]), Err(MixedInput));
    assert_eq!(fft.end_range(), Err(RangeLength));
    fft.push_window(1, &full).unwrap();
    assert_eq!(fft.push_window(1, &full[..4]), Err(RangeLength));
    assert_eq!(
        fft.push_window(1, &[0.0, 0.0, f32::NAN, 0.0, 0.0]),
        Err(NonFiniteSample {
            frame: N as u64 + 2,
            channel: 1
        })
    );
    fft.push_window(1, &full[..5]).unwrap();
    fft.end_range().unwrap();
    assert_eq!(fft.push_planar(&[]), Err(BlockShape));
    assert_eq!(fft.push_planar(&[&[0.0], &[]]), Err(BlockShape));
    assert_eq!(fft.push_interleaved(&[1.0]), Err(BlockShape));
    fft.push_interleaved(&[1.0, 0.0]).unwrap();
    assert_eq!(fft.push_window(0, &full), Err(MixedInput));
    let mut bad = vec![0.0; 2 * N + 2];
    bad[2 * N + 1] = f32::INFINITY;
    assert_eq!(
        fft.push_interleaved(&bad),
        Err(NonFiniteSample {
            frame: (2 * N + 6) as u64,
            channel: 1
        })
    );
    let report = fft.finish().unwrap();
    assert_eq!(report.frames, N as u64 + 6);
    assert_eq!(report.windows, 6);
    let mut chosen = SelectionFft::for_channel(48000, 2, 1).unwrap();
    chosen.push_planar(&[&[f32::NAN], &[0.0]]).unwrap();
    assert_eq!(chosen.finish().unwrap().peak, None);
}

#[test]
fn rta_frequency_grid_and_levels_are_stable_across_speed_and_warp_settings() {
    let pcm = tone(48000, 1000.0, 0.5, 6 * RTA_STEP);
    let mut rta = Rta::new(48000, 1, Rapid, Bark).unwrap();
    for warp in [Bark, Medium, High] {
        rta.configure(Rapid, warp);
        assert!(rta.latest().is_none());
        assert_eq!(rta.push_interleaved(&pcm).unwrap(), 6);
        let trace = rta.latest().unwrap();
        assert!(trace.hz.windows(2).all(|p| p[0] < p[1]));
        assert!(trace.hz[0] >= 15.0 && *trace.hz.last().unwrap() <= 22000.0);
        let (i, &peak) = trace
            .flat_tenths
            .iter()
            .enumerate()
            .max_by_key(|(_, p)| *p)
            .unwrap();
        println!(
            "{warp:?} nearest RTA peak at {} Hz, tenths {peak}",
            trace.hz[i]
        );
        assert!((trace.hz[i] - 1000.0).abs() <= trace.hz[i + 1] - trace.hz[i - 1]);
        assert!((peak + 60).abs() < 8);
        rta.configure(Rapid, warp);
        assert!(rta.latest().is_some());
    }
    let mut levels = Vec::new();
    for speed in [Rapid, Fast, Moderate, Slow, Noise] {
        rta.configure(speed, Medium);
        rta.push_interleaved(&pcm[..RTA_STEP]).unwrap();
        levels.push(*rta.latest().unwrap().flat_tenths.iter().max().unwrap());
    }
    assert!(levels.windows(2).all(|p| p[1] < p[0]));
}

#[test]
fn rta_emits_only_complete_steps_and_distinguishes_channels_and_restarts() {
    let n = 2 * RTA_STEP + 17;
    let a = tone(48000, 440.0, 0.45, n);
    let b = tone(48000, 9000.0, 0.9, n);
    let pcm: Vec<_> = a.iter().zip(&b).flat_map(|(&a, &b)| [a, b]).collect();
    let mut stereo = Rta::new(48000, 2, Fast, Medium).unwrap();
    assert_eq!(
        stereo.push_interleaved(&pcm[..2 * RTA_STEP - 2]).unwrap(),
        0
    );
    assert!(stereo.latest().is_none());
    assert_eq!(
        stereo.push_interleaved(&pcm[2 * RTA_STEP - 2..]).unwrap(),
        2
    );
    let frozen = stereo.latest().unwrap();
    assert_eq!(frozen.end, 2 * RTA_STEP as u64);
    let mut expected = Rta::new(48000, 2, Fast, Medium).unwrap();
    expected.push_planar(&[&a, &b]).unwrap();
    assert_eq!(frozen, expected.latest().unwrap());
    let [mut left, mut right] =
        [0, 1].map(|c| Rta::for_channel(48000, 2, c, Fast, Medium).unwrap());
    for block in pcm.chunks(14) {
        left.push_interleaved(block).unwrap();
        right.push_interleaved(block).unwrap();
    }
    let (l, r) = (left.latest().unwrap(), right.latest().unwrap());
    assert_ne!(l.tenths, r.tenths);
    for i in 0..frozen.hz.len() {
        assert_eq!(frozen.tenths[i], l.tenths[i].max(r.tenths[i]));
        assert_eq!(
            frozen.flat_tenths[i],
            l.flat_tenths[i].max(r.flat_tenths[i])
        );
    }
    let mut bad = vec![0.0; 2 * RTA_STEP];
    *bad.last_mut().unwrap() = f32::NAN;
    assert_eq!(
        stereo.push_interleaved(&bad),
        Err(NonFiniteSample {
            frame: (n + RTA_STEP - 1) as u64,
            channel: 1
        })
    );
    assert_eq!(stereo.latest(), expected.latest());
    stereo.reset();
    assert!(stereo.latest().is_none());
    stereo.push_interleaved(&vec![0.0; 2 * RTA_STEP]).unwrap();
    assert!(stereo.latest().unwrap().tenths.iter().all(|&v| v == -1500));
    assert!(matches!(
        Rta::new(48000, 17, Fast, Medium),
        Err(InvalidChannelCount)
    ));
}

#[test]
fn analysis_worker_reuses_all_buffers_including_output_and_configuration() {
    let mut selection = SelectionFft::new(48000, 2).unwrap();
    let mut rta = Rta::new(48000, 2, Slow, Bark).unwrap();
    let data = tone(48000, 997.0, 0.5, N);
    let mut steps = 0;
    let operations = realtime::measure(|| {
        for block in data.chunks(512) {
            selection.push_interleaved(block).unwrap();
            steps += rta.push_interleaved(block).unwrap();
        }
        selection.end_range().unwrap();
        selection.push_window(0, &data).unwrap();
        selection.push_window(1, &data).unwrap();
        std::hint::black_box(selection.finalize().unwrap());
        std::hint::black_box(rta.latest().unwrap());
        rta.configure(Moderate, High);
        rta.configure(Fast, Medium);
        selection.reset();
        rta.reset();
    });
    assert_eq!(operations, 0);
    assert_eq!(steps, 4);
}
