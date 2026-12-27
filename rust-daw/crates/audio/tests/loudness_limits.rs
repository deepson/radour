// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02 coverage for the limits of clip.loudness. Only synthetic PCM.
//! Heavy differential probes are separate from routine package tests.
use daw_lab_audio::loudness::{LoudnessError, LoudnessMeter, LoudnessReport};
use std::f64::consts::TAU;
use std::io::Write;

#[path = "loudness_limits/ffmpeg.rs"]
mod ffmpeg;
#[path = "loudness_limits/gates.rs"]
mod gates;
#[path = "loudness_limits/host.rs"]
mod host;
#[path = "loudness_limits/rounding.rs"]
mod rounding;

#[derive(Clone, Copy, Debug)]
enum Wave {
    Tone(f64),
    EndPair,
    EarlierPeak,
    LastStep(f64),
    Relative(f64),
    Islands(f64),
    Steps,
    Intersample,
    Invalid,
}

#[derive(Clone, Copy, Debug)]
struct Case {
    rate: u32,
    channels: u16,
    frames: u32,
    wave: Wave,
}

impl Case {
    fn mono(rate: u32, frames: u32, wave: Wave) -> Self {
        Self {
            rate,
            channels: 1,
            frames,
            wave,
        }
    }

    fn max_length(rate: u32, channels: u16, floor: f64) -> Self {
        Self {
            rate,
            channels,
            frames: rate * 300 / u32::from(channels),
            wave: Wave::Islands(floor),
        }
    }

    fn signal(self, frame: u32) -> f32 {
        let hz = f64::from(self.rate);
        let phase = |i| TAU * f64::from(i) / hz;
        let tone = |a| a * (1000. * phase(frame)).sin();
        let value = match self.wave {
            Wave::Tone(level) => tone(level),
            Wave::EndPair => {
                if frame + 2 >= self.frames {
                    -1.
                } else {
                    0.
                }
            }
            Wave::EarlierPeak => match frame {
                1024..=1025 => 0.65,
                i if i + 2 >= self.frames => -0.8,
                _ => 0.,
            },
            Wave::Relative(level) => tone(match frame / self.rate {
                0..=2 => 0.1,
                3..=5 => 0.,
                _ => level,
            }),
            Wave::LastStep(base) => tone(if frame >= boundary(self.rate, 4) {
                0.8
            } else {
                base
            }),
            Wave::Steps => tone(match frame / self.rate {
                0..=2 => 0.1,
                3..=5 => 0.01,
                6..=8 => 0.0001,
                _ => 0.04,
            }),
            Wave::Islands(floor) => {
                let r = self.rate;
                // Three short, unequal, smoothly gated synthetic bursts separated
                // by long gaps. A continuous optional 1 kHz bed stays below gate.
                let bed = if floor == 0. { 0. } else { tone(floor) };
                let (start, width, gain) = if (r..r + 7 * r / 10).contains(&frame) {
                    (r, 7 * r / 10, 0.25)
                } else if (self.frames / 2..self.frames / 2 + 45 * r / 100).contains(&frame) {
                    (self.frames / 2, 45 * r / 100, 0.02)
                } else if (self.frames - r..self.frames - r + 35 * r / 100).contains(&frame) {
                    (self.frames - r, 35 * r / 100, 0.10)
                } else {
                    return bed as f32;
                };
                let x = frame - start;
                let t = phase(x);
                let fade = (f64::from(x.min(width - 1 - x)) * 100. / hz).min(1.);
                let carrier =
                    0.5 * (191. * t).sin() + 0.3 * (997. * t).sin() + 0.2 * (3051. * t).sin();
                bed + gain * carrier * fade
            }
            Wave::Intersample => {
                let fade = (f64::from(frame.min(self.frames - 1 - frame)) / 256.).min(1.);
                1.1 * (TAU * (f64::from(frame) + 0.5) / 4.).sin() * fade
            }
            Wave::Invalid => f64::NAN,
        };
        value as f32
    }

    fn stream(self, mut consume: impl FnMut(&[f32])) {
        let mut block = Vec::with_capacity(8192 * usize::from(self.channels));
        for start in (0..self.frames).step_by(8192) {
            block.clear();
            for frame in start..(start + 8192).min(self.frames) {
                let value = self.signal(frame);
                block.push(value);
                if self.channels == 2 {
                    block.push(-0.5 * value);
                }
            }
            consume(&block);
        }
    }

    fn measure(self) -> LoudnessReport {
        let mut meter = LoudnessMeter::new(self.rate, self.channels).unwrap();
        self.stream(|block| meter.push_interleaved(block).unwrap());
        check(self, meter.finish())
    }
}

fn boundary(rate: u32, step: u32) -> u32 {
    (step * rate + 5) / 10
}

// Same 48 kHz cases for the selection reader and FFmpeg. 58 complete native
// pages give 19 observations, while a single extra frame triggers padding
// and the twentieth short-term observation in Vamp.
fn range_cases() -> [(u32, Wave); 12] {
    [
        (143999, Wave::Tone(0.1)),
        (144000, Wave::Steps),
        (163200, Wave::Steps),
        (288000, Wave::Steps),
        (475136, Wave::Tone(0.1)),
        (475137, Wave::Tone(0.1)),
        (576000, Wave::Steps),
        (960000, Wave::Tone(0.000444)),
        (960000, Wave::Tone(0.00045)),
        (960000, Wave::Tone(0.001)),
        (1440000, Wave::Tone(0.001)),
        (1440000, Wave::Tone(0.1)),
    ]
}

fn write_pcm(block: &[f32], output: &mut impl Write, bytes: &mut Vec<u8>) {
    bytes.clear();
    for x in block {
        bytes.extend_from_slice(&x.to_ne_bytes());
    }
    output.write_all(bytes).unwrap();
}

fn check(case: Case, report: LoudnessReport) -> LoudnessReport {
    assert_eq!(report.frames, u64::from(case.frames));
    assert_eq!(report.rate, case.rate);
    assert_eq!(report.channels, case.channels);
    let readings = [
        report.integrated_lufs,
        report.momentary_lufs,
        report.short_term_lufs,
        report.max_momentary_lufs,
        report.max_short_term_lufs,
        report.range_lu,
        report.sample_peak_dbfs,
        report.true_peak_dbtp,
    ];
    // Check numbers *before* serialising. JSON maps NaN to null as well.
    assert!(
        readings.into_iter().flatten().all(f64::is_finite),
        "{case:?} {report:?}"
    );
    assert!(report.true_peak_dbtp >= report.sample_peak_dbfs);
    report
}

#[test]
fn one_frame_either_side_of_a_complete_window() {
    for rate in [8000, 11025, 44100, 47999, 48000, 96000, 384000] {
        let first = boundary(rate, 4);
        let next = boundary(rate, 5);
        let signal = |frames| Case::mono(rate, frames, Wave::LastStep(0.01)).measure();
        let short = signal(first - 1);
        assert!(short.integrated_lufs.is_none() && short.momentary_lufs.is_none());
        let complete = signal(first);
        let partial = signal(next - 1);
        let two = signal(next);
        assert_eq!(complete.integrated_lufs, complete.momentary_lufs);
        assert_eq!(complete.integrated_lufs, partial.integrated_lufs);
        assert_eq!(complete.max_momentary_lufs, partial.max_momentary_lufs);
        assert!(partial.true_peak_dbtp.unwrap() > complete.true_peak_dbtp.unwrap() + 30.);
        assert!(two.integrated_lufs.unwrap() > complete.integrated_lufs.unwrap() + 30.);
        let tail = |frames| Case::mono(rate, frames, Wave::LastStep(0.)).measure();
        assert_eq!(tail(next - 1).integrated_lufs, None);
        assert!(tail(next).integrated_lufs.is_some());
    }
}

#[test]
fn extremes_and_rejected_samples_do_not_leak_nonfinite_readings() {
    let case = Case::mono(8000, 24000, Wave::Tone(0.));
    for level in [f32::MIN_POSITIVE, f32::from_bits(1), f32::MAX] {
        let mut meter = LoudnessMeter::new(case.rate, 1).unwrap();
        for invalid in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(
                meter.push_interleaved(&[level, invalid]),
                Err(LoudnessError::NonFiniteSample {
                    frame: 1,
                    channel: 0
                })
            );
        }
        let pcm: Vec<_> = (0..case.frames)
            .map(|i| if i % 2 == 0 { level } else { -level })
            .collect();
        meter.push_interleaved(&pcm).unwrap();
        let report = check(case, meter.finish());
        assert_eq!(report.integrated_lufs.is_some(), level > 1.);
        assert!(report.sample_peak_dbfs.is_some());
    }
}
