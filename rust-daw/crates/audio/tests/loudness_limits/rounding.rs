// SPDX-License-Identifier: GPL-3.0-or-later
//! Remeasure the actual samples separately from the gain prediction.
//! PCM16 and PCM24 below model nearest rounding with no dither or codec.
use super::{Case, LoudnessMeter, Wave, boundary, check};
use daw_lab_audio::loudness::normalize::{NormalizationError, Outcome, plan};

fn meter(case: Case, samples: &[f32]) -> LoudnessMeter {
    let mut result = LoudnessMeter::new(case.rate, case.channels).unwrap();
    for block in samples.chunks(257 * usize::from(case.channels)) {
        result.push_interleaved(block).unwrap();
    }
    result
}

fn input(case: Case) -> Vec<f32> {
    let mut data = Vec::new();
    case.stream(|block| data.extend_from_slice(block));
    data
}

#[test]
fn rounding_to_fixed_point_can_exceed_a_verified_float_ceiling() {
    // At -1 dBTP the two-sample peak clips the requested ceiling while the
    // individual samples remain below -3 dBFS. At -60 dBTP a plain 1 kHz
    // sine is a counterexample even when rounding to 24-bit PCM.
    for (wave, ceiling, bits) in [
        (Wave::EarlierPeak, -1., 16),
        (Wave::Tone(0.1), -3., 16),
        (Wave::Tone(0.1), -60., 24),
    ] {
        let case = Case::mono(48000, 19200, wave);
        let mut data = input(case);
        let gain = plan(meter(case, &data), 0., ceiling).unwrap();
        gain.apply(&mut data).unwrap();
        let float = check(case, meter(case, &data).finish());
        let verified = gain.verify(&float).unwrap();
        assert_eq!(verified.outcome, Outcome::PeakLimited);
        assert!(verified.headroom_db > 0.000099 && verified.headroom_db < 0.000101);
        let scale = 2_f64.powi(bits - 1);
        for sample in &mut data {
            let code = (f64::from(*sample) * scale)
                .round()
                .clamp(-scale, scale - 1.);
            *sample = (code / scale) as f32;
        }
        let fixed = check(case, meter(case, &data).finish());
        println!(
            "{wave:?} {ceiling} dBTP Float32 sample {:.8} TP {:.8}, PCM{bits} sample {:.8} TP {:.8}",
            float.sample_peak_dbfs.unwrap(),
            float.true_peak_dbtp.unwrap(),
            fixed.sample_peak_dbfs.unwrap(),
            fixed.true_peak_dbtp.unwrap()
        );
        assert_eq!(gain.verify(&fixed), Err(NormalizationError::PeakExceeded));
        if matches!(wave, Wave::EarlierPeak) {
            assert!(fixed.sample_peak_dbfs.unwrap() < -3.);
        } else {
            assert!(fixed.sample_peak_dbfs.unwrap() > ceiling);
        }
    }
}

#[test]
#[ignore = "extended rate, channel, signal, length and ceiling sweep"]
fn float_gain_before_and_after_a_hop() {
    let mut count = 0;
    let mut errors = [0_f64; 2];
    let mut min_headroom = f64::INFINITY;
    for rate in [44100, 48000, 96000] {
        let start = boundary(rate, 4);
        let next = boundary(rate, 5);
        for channels in [1, 2] {
            for frames in [start - 1, start, start + 1, next - 1, next] {
                for wave in [
                    Wave::Tone(0.1),
                    Wave::Intersample,
                    Wave::LastStep(0.01),
                    Wave::EarlierPeak,
                ] {
                    let case = Case {
                        rate,
                        channels,
                        frames,
                        wave,
                    };
                    let source = input(case);
                    for ceiling in [-3., -1., -0.1, -0.00001] {
                        let gain = plan(meter(case, &source), 0., ceiling);
                        if frames < start {
                            assert_eq!(gain.unwrap_err(), NormalizationError::TooShort);
                            continue;
                        }
                        let gain = gain.unwrap();
                        let mut rendered = source.clone();
                        for block in rendered.chunks_mut(113) {
                            gain.apply(block).unwrap();
                        }
                        let after = check(case, meter(case, &rendered).finish());
                        let verification = gain.verify(&after).unwrap();
                        let sample = after.sample_peak_dbfs.unwrap();
                        let tp = after.true_peak_dbtp.unwrap();
                        assert!(sample <= tp && tp <= ceiling);
                        let exact_sample = 20.
                            * f64::from(rendered.iter().map(|x| x.abs()).fold(0., f32::max))
                                .log10();
                        assert_eq!(sample, exact_sample);
                        errors[0] = errors[0].max(
                            (sample - gain.before.sample_peak_dbfs.unwrap() - gain.gain_db).abs(),
                        );
                        errors[1] = errors[1]
                            .max((tp - gain.before.true_peak_dbtp.unwrap() - gain.gain_db).abs());
                        min_headroom = min_headroom.min(verification.headroom_db);
                        count += 1;
                    }
                }
            }
        }
    }
    println!(
        "{count} Float32 outputs, max rounding sample {:.10} dB, TP {:.10} dB, min headroom {min_headroom:.10} dB",
        errors[0], errors[1]
    );
    assert_eq!(count, 384);
    assert!(errors.iter().all(|err| *err < 0.000002));
    assert!(min_headroom > 0.000098);
}
