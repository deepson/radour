// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::wave::{
    Encoding, WaveLayout,
    writer::{Container, Report, Spec, WaveWriter},
};
use std::io::{self, Cursor, ErrorKind, Write};

#[path = "support/realtime.rs"]
mod realtime;

const STEREO: Spec = Spec {
    rate: 48000,
    channels: 2,
    frames: 2,
    encoding: Encoding::F32,
    time_reference: None,
    tpdf_seed: None,
};

fn export(spec: Spec, samples: &[f32], block: usize) -> (Vec<u8>, Report) {
    let mut data = Vec::with_capacity(spec.file_bytes().unwrap() as usize);
    let mut writer = WaveWriter::new(&mut data, spec).unwrap();
    let ops = realtime::measure(|| {
        for chunk in samples.chunks(block * usize::from(spec.channels)) {
            writer.write_interleaved(chunk).unwrap();
        }
    });
    let report = writer.finish().unwrap();
    assert_eq!(ops, 0);
    assert_eq!(report.frames, spec.frames);
    assert!(!report.rf64);
    assert_eq!(data.len() as u64, spec.file_bytes().unwrap());
    (data, report)
}

fn decode(data: &[u8]) -> Vec<f32> {
    let mut file = Cursor::new(data);
    let layout = WaveLayout::inspect(&mut file).unwrap();
    let mut out = vec![0.; layout.frames() as usize * usize::from(layout.channels())];
    layout
        .read_interleaved(&mut file, 0, &mut out, &mut vec![0; data.len()])
        .unwrap();
    out
}

#[test]
fn float_preserves_bits_and_all_channels_in_both_input_layouts() {
    let values = [
        -0.,
        0.,
        1.5,
        -4.,
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        f32::MAX,
        f32::MIN,
    ];
    for channels in [1, 2, 6, 64] {
        let n = usize::from(channels);
        let spec = Spec {
            channels,
            frames: 257,
            time_reference: Some((1u64 << 40) + 991),
            ..STEREO
        };
        let pcm: Vec<_> = (0..257 * n)
            .map(|i| if i < 8 { values[i] } else { i as f32 / 123. })
            .collect();
        let (bytes, report) = export(spec, &pcm, 31);
        assert_eq!(report.saturated_samples, 0);
        let bext = bytes.windows(4).position(|w| w == b"bext").unwrap() + 8;
        assert_eq!(
            bytes[bext + 338..bext + 346],
            spec.time_reference.unwrap().to_le_bytes()
        );
        assert_eq!(bytes[bext + 346..bext + 348], [0, 0]);
        for (x, y) in pcm.iter().zip(decode(&bytes)) {
            assert_eq!(x.to_bits(), y.to_bits());
        }
        let mut planar = Vec::new();
        let mut writer = WaveWriter::new(&mut planar, spec).unwrap();
        let mut planes = vec![vec![f32::NAN; 33]; n];
        for block in pcm.chunks(n * 33) {
            for (i, sample) in block.iter().enumerate() {
                planes[i % n][i / n] = *sample;
            }
            writer.write_planar(&planes, block.len() / n).unwrap();
        }
        assert_eq!(writer.finish().unwrap(), report);
        assert_eq!(bytes, planar);
    }
}

#[test]
fn signed_pcm_rounds_ties_to_even_reports_saturation_and_pads_odd_payloads() {
    for (encoding, scale, width) in [(Encoding::I16, 32768, 2), (Encoding::I24, 8388608, 3)] {
        let s = scale as f32;
        let pcm = [
            -1.,
            1.,
            -0.,
            0.5 / s,
            1.5 / s,
            2.5 / s,
            -0.5 / s,
            -1.5 / s,
            -2.5 / s,
        ];
        let codes = [-scale, scale - 1, 0, 0, 2, 2, 0, -2, -2];
        let spec = Spec {
            encoding,
            frames: 9,
            channels: 1,
            ..STEREO
        };
        let (file, report) = export(spec, &pcm, 2);
        assert_eq!(report.saturated_samples, 1);
        assert_eq!(&file[36..40], b"data");
        assert_eq!(&file[40..44], &((width * 9) as u32).to_le_bytes());
        assert_eq!(file.len(), 44 + width * 9 + width % 2);
        if width == 3 {
            assert_eq!(file.last(), Some(&0));
        }
        for (&code, sample) in codes.iter().zip(decode(&file)) {
            assert_eq!(sample, code as f32 / s);
        }
    }
}

#[test]
fn partial_failures_and_bad_input_cannot_be_finished() {
    for bad in [
        Spec {
            rate: 7999,
            ..STEREO
        },
        Spec {
            rate: 384001,
            ..STEREO
        },
        Spec {
            channels: 0,
            ..STEREO
        },
        Spec {
            channels: 65,
            ..STEREO
        },
        Spec {
            frames: 0,
            ..STEREO
        },
        Spec {
            frames: u64::MAX,
            ..STEREO
        },
        Spec {
            frames: u64::MAX / 8,
            ..STEREO
        },
        Spec {
            frames: (i64::MAX as u64) / 8,
            ..STEREO
        },
        Spec {
            time_reference: Some(i64::MAX as u64),
            ..STEREO
        },
        Spec {
            time_reference: Some(u64::MAX),
            ..STEREO
        },
        Spec {
            encoding: Encoding::F64,
            ..STEREO
        },
        Spec {
            encoding: Encoding::I32,
            ..STEREO
        },
        Spec {
            tpdf_seed: Some(0),
            ..STEREO
        },
    ] {
        let mut file = Vec::new();
        assert!(bad.file_bytes().is_err());
        assert!(WaveWriter::new(&mut file, bad).is_err());
        assert!(file.is_empty());
    }
    let mut file = Vec::new();
    let mut writer = WaveWriter::new(&mut file, STEREO).unwrap();
    writer.write_interleaved(&[0., 0.]).unwrap();
    assert_eq!(
        writer.finish().unwrap_err().kind(),
        ErrorKind::UnexpectedEof
    );
    assert!(WaveLayout::inspect(&mut Cursor::new(file)).is_err());

    for (encoding, pcm) in [
        (Encoding::F32, &[0.][..]),
        (Encoding::F32, &[0.; 6]),
        (Encoding::F32, &[0., f32::NAN]),
        (Encoding::I16, &[0., f32::INFINITY]),
        (Encoding::I24, &[0., -1.0001]),
        (Encoding::I16, &[1.0001, 0.]),
    ] {
        let mut writer = WaveWriter::new(io::sink(), Spec { encoding, ..STEREO }).unwrap();
        assert!(writer.write_interleaved(pcm).is_err());
        assert!(writer.write_interleaved(&[0.; 4]).is_err());
        assert_eq!(writer.finish().unwrap_err().kind(), ErrorKind::BrokenPipe);
    }
    for planes in [vec![vec![0.; 2]], vec![vec![0.; 2], vec![0.]]] {
        let mut writer = WaveWriter::new(io::sink(), STEREO).unwrap();
        assert!(writer.write_planar(&planes, 2).is_err());
        assert!(writer.finish().is_err());
    }
}

struct Limited {
    bytes: Vec<u8>,
    capacity: usize,
    fail_flush: bool,
    interrupt: bool,
}

impl Write for Limited {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if std::mem::take(&mut self.interrupt) {
            return Err(ErrorKind::Interrupted.into());
        }
        let n = data.len().min(7).min(self.capacity - self.bytes.len());
        self.bytes.extend_from_slice(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.fail_flush {
            Err(ErrorKind::StorageFull.into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn short_writes_are_retried_and_zero_or_flush_errors_are_visible() {
    let spec = Spec {
        frames: 5000,
        ..STEREO
    };
    let pcm = vec![0.25; 10000];
    let (reference, _) = export(spec, &pcm, 37);
    let limited = |capacity| Limited {
        bytes: Vec::new(),
        capacity,
        fail_flush: false,
        interrupt: true,
    };
    let mut sink = limited(reference.len());
    let mut writer = WaveWriter::new(&mut sink, spec).unwrap();
    writer.write_interleaved(&pcm).unwrap();
    writer.finish().unwrap();
    assert_eq!(sink.bytes, reference);
    assert!(WaveWriter::new(limited(10), spec).is_err());
    let mut writer = WaveWriter::new(limited(123), spec).unwrap();
    assert_eq!(
        writer.write_interleaved(&pcm).unwrap_err().kind(),
        ErrorKind::WriteZero
    );
    assert!(writer.finish().is_err());
    let mut writer = WaveWriter::new(limited(reference.len() - 1), spec).unwrap();
    writer.write_interleaved(&pcm).unwrap();
    assert_eq!(writer.finish().unwrap_err().kind(), ErrorKind::WriteZero);
    let mut sink = limited(reference.len());
    sink.fail_flush = true;
    let mut writer = WaveWriter::new(&mut sink, spec).unwrap();
    writer.write_interleaved(&pcm).unwrap();
    assert_eq!(writer.finish().unwrap_err().kind(), ErrorKind::StorageFull);
}

#[test]
fn riff_to_rf64_threshold_includes_all_headers_padding_and_bext() {
    for (encoding, width, base) in [
        (Encoding::F32, 4, 58),
        (Encoding::I16, 2, 44),
        (Encoding::I24, 3, 44),
    ] {
        for time_reference in [None, Some((1u64 << 32) + 11)] {
            let header = base + if time_reference.is_some() { 610 } else { 0 };
            let last = (u64::from(u32::MAX) - 1 - header) / width;
            for frames in [last, last + 1, (1u64 << 32) + 3] {
                let spec = Spec {
                    encoding,
                    time_reference,
                    channels: 1,
                    frames,
                    ..STEREO
                };
                let mut bytes = Vec::new();
                // Inspect only the declared header, never materialise GiBs.
                drop(WaveWriter::new(&mut bytes, spec).unwrap());
                let payload = frames * width;
                let file = spec.file_bytes().unwrap();
                assert_eq!(file, bytes.len() as u64 + payload + (payload & 1));
                if frames == last {
                    assert!(file < 1 << 32);
                    assert_eq!(&bytes[..4], b"RIFF");
                    assert_eq!(bytes[4..8], ((file - 8) as u32).to_le_bytes());
                    assert_eq!(bytes[bytes.len() - 4..], (payload as u32).to_le_bytes());
                } else {
                    assert_eq!(&bytes[..4], b"RF64");
                    assert_eq!(&bytes[12..16], b"ds64");
                    assert_eq!(bytes.len() as u64, header + 36);
                    assert_eq!(bytes[20..28], (file - 8).to_le_bytes());
                    assert_eq!(bytes[28..36], payload.to_le_bytes());
                    assert_eq!(bytes[36..44], frames.to_le_bytes());
                    assert_eq!(bytes[bytes.len() - 4..], u32::MAX.to_le_bytes());
                }
            }
        }
    }
}

#[test]
fn tpdf_repeats_across_blocks_and_channels_have_independent_noise() {
    let n = 131072usize;
    let seed = 0x9eca_1f0a_8afb_0712;
    for (encoding, scale) in [(Encoding::I16, 32768.), (Encoding::I24, 8388608.)] {
        let spec = Spec {
            encoding,
            frames: n as u64,
            tpdf_seed: Some(seed),
            ..STEREO
        };
        let zeros = vec![0.; n * 2];
        let (a, report) = export(spec, &zeros, 1);
        assert_eq!(report.saturated_samples, 0);
        let mut b = Vec::new();
        let mut writer = WaveWriter::new(&mut b, spec).unwrap();
        for block in zeros[..n].chunks(113) {
            writer.write_planar(&[block, block], block.len()).unwrap();
        }
        writer.finish().unwrap();
        assert_eq!(a, b);
        let (c, _) = export(
            Spec {
                tpdf_seed: Some(seed + 1),
                ..spec
            },
            &zeros,
            4096,
        );
        assert_ne!(a, c);
        let pcm = decode(&a);
        let mut histogram = [[0; 3]; 2];
        let mut cross = 0.;
        let mut cross_delay = 0.;
        let mut autocorr = 0.;
        let mut prior = 0.;
        for frame in pcm.as_chunks::<2>().0 {
            let [left, right] = frame.map(|sample| f64::from(sample) * scale);
            for (ch, code) in [left, right].into_iter().enumerate() {
                assert!(matches!(code, -1. | 0. | 1.));
                histogram[ch][(code + 1.) as usize] += 1;
            }
            cross += left * right;
            cross_delay += prior * right;
            autocorr += prior * left;
            prior = left;
        }
        // Quantised triangular dither at zero gives 1/8, 3/4, 1/8.
        for [low, zero, high] in histogram {
            for (count, probability) in [(low, 0.125), (zero, 0.75), (high, 0.125)] {
                assert!((f64::from(count) / n as f64 - probability).abs() < 0.005);
            }
        }
        for covariance in [cross, cross_delay, autocorr] {
            assert!((covariance * 4. / n as f64).abs() < 0.015);
        }
        println!(
            "{encoding:?} noise {histogram:?}, normalized cross {:.6}, lagged {:.6}",
            cross * 4. / n as f64,
            cross_delay * 4. / n as f64
        );
    }
}

const EXTRA: [Container; 3] = [Container::Aiff, Container::Caf, Container::Wave64];

#[test]
fn containers_share_quantisation_dither_channel_order_and_float_bits() {
    for encoding in [Encoding::F32, Encoding::I16, Encoding::I24] {
        for (rate, channels, frames) in [
            (8000, 1, 1),
            (44100, 1, 1009),
            (48001, 3, 10931),
            (96000, 6, 523),
            (384000, 64, 257),
        ] {
            let spec = Spec {
                rate,
                channels,
                encoding,
                frames,
                tpdf_seed: (encoding != Encoding::F32).then_some(0xf235_7645_cd98_9812),
                ..STEREO
            };
            let n = usize::from(channels);
            let pcm: Vec<_> = (0..frames as usize * n)
                .map(|i| match i % 67 {
                    0 => -0.,
                    1 => 1.,
                    2 => -1.,
                    3 if encoding == Encoding::F32 => f32::from_bits(1),
                    4 if encoding == Encoding::F32 => -2.5,
                    5 if encoding == Encoding::F32 => f32::MAX,
                    _ => (i as i32).wrapping_mul(0x7142_31b7) as f32 / 2147483648.,
                })
                .collect();
            let (wav, reference) = export(spec, &pcm, 31);
            let expected = decode(&wav);
            for container in [
                Container::Wav,
                Container::Aiff,
                Container::Caf,
                Container::Wave64,
            ] {
                let bytes = spec.file_bytes_for(container).unwrap();
                let mut file = Vec::with_capacity(bytes as usize);
                let mut writer = WaveWriter::new_in(&mut file, spec, container).unwrap();
                let mut planes = vec![vec![0.; 37]; n];
                let allocations = realtime::measure(|| {
                    for block in pcm.chunks(37 * n) {
                        for (i, s) in block.iter().enumerate() {
                            planes[i % n][i / n] = *s;
                        }
                        writer.write_planar(&planes, block.len() / n).unwrap();
                    }
                });
                assert_eq!(allocations, 0);
                assert_eq!(writer.finish().unwrap(), reference);
                assert_eq!(file.len() as u64, bytes);
                spec.verify_header(container, &mut Cursor::new(&file))
                    .unwrap();
                if container == Container::Wav {
                    assert_eq!(wav, file);
                    assert_eq!(spec.file_bytes().unwrap(), bytes);
                }
                for (i, (x, y)) in expected.iter().zip(decode(&file)).enumerate() {
                    assert_eq!(
                        x.to_bits(),
                        y.to_bits(),
                        "{container:?} {spec:?} sample={i}"
                    );
                }
            }
        }
    }
}

#[test]
fn no_silent_metadata_loss_unsupported_encoding_or_oversized_container() {
    for container in EXTRA {
        for spec in [
            Spec {
                time_reference: Some(0),
                ..STEREO
            },
            Spec {
                time_reference: Some(12345),
                encoding: Encoding::I24,
                ..STEREO
            },
            Spec {
                tpdf_seed: Some(0),
                ..STEREO
            },
            Spec {
                encoding: Encoding::I32,
                ..STEREO
            },
            Spec {
                encoding: Encoding::F64,
                ..STEREO
            },
            Spec {
                rate: 7999,
                ..STEREO
            },
            Spec {
                channels: 65,
                ..STEREO
            },
            Spec {
                frames: 0,
                ..STEREO
            },
            Spec {
                frames: u64::MAX,
                ..STEREO
            },
            Spec {
                frames: i64::MAX as u64 / 8,
                ..STEREO
            },
        ] {
            let mut sink = Vec::new();
            assert!(spec.file_bytes_for(container).is_err());
            assert!(WaveWriter::new_in(&mut sink, spec, container).is_err());
            assert!(sink.is_empty());
        }
        let spec = Spec {
            encoding: Encoding::I16,
            ..STEREO
        };
        let mut writer = WaveWriter::new_in(io::sink(), spec, container).unwrap();
        assert!(writer.write_interleaved(&[0., 1.1]).is_err());
        assert_eq!(writer.finish().unwrap_err().kind(), ErrorKind::BrokenPipe);
        let mut writer = WaveWriter::new_in(io::sink(), spec, container).unwrap();
        writer.write_interleaved(&[0., 1.]).unwrap();
        assert_eq!(
            writer.finish().unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    }
    for (encoding, width, header) in [
        (Encoding::I16, 2, 54),
        (Encoding::I24, 3, 54),
        (Encoding::F32, 4, 72),
    ] {
        let frames = (u64::from(u32::MAX) - 1 - header) / width;
        let spec = Spec {
            encoding,
            frames,
            channels: 1,
            ..STEREO
        };
        let mut bytes = Vec::new();
        drop(WaveWriter::new_in(&mut bytes, spec, Container::Aiff).unwrap());
        assert_eq!(bytes.len() as u64, header);
        let file = spec.file_bytes_for(Container::Aiff).unwrap();
        assert_eq!(file, header + (frames * width).next_multiple_of(2));
        assert_eq!(bytes[4..8], ((file - 8) as u32).to_be_bytes());
        let next = Spec {
            frames: frames + 1,
            ..spec
        };
        assert_eq!(
            next.file_bytes_for(Container::Aiff).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        assert!(WaveWriter::new_in(io::sink(), next, Container::Aiff).is_err());
    }
}

#[test]
fn verify_header_rejects_replaced_fields_wrong_lengths_and_invalid_padding() {
    for container in [
        Container::Wav,
        Container::Aiff,
        Container::Caf,
        Container::Wave64,
    ] {
        let spec = Spec {
            channels: 1,
            frames: 3,
            encoding: Encoding::I24,
            time_reference: (container == Container::Wav).then_some(1 << 35),
            ..STEREO
        };
        let mut bytes = Vec::new();
        let mut writer = WaveWriter::new_in(&mut bytes, spec, container).unwrap();
        writer.write_interleaved(&[0., 0.5, -1.]).unwrap();
        writer.finish().unwrap();
        let verify = |b: &[u8]| spec.verify_header(container, &mut Cursor::new(b));
        verify(&bytes).unwrap();
        let pad = usize::from(matches!(container, Container::Aiff | Container::Wav));
        let header = bytes.len() - 9 - pad;
        for i in 0..header {
            bytes[i] ^= 1;
            assert!(verify(&bytes).is_err(), "{container:?} at {i}");
            bytes[i] ^= 1;
        }
        if pad != 0 {
            *bytes.last_mut().unwrap() = 1;
            assert!(verify(&bytes).is_err());
            *bytes.last_mut().unwrap() = 0;
        }
        assert!(verify(&bytes[..bytes.len() - 1]).is_err());
        bytes.push(0);
        assert!(verify(&bytes).is_err());
        bytes.pop();
        let other = Spec {
            rate: 44100,
            ..spec
        };
        assert!(
            other
                .verify_header(container, &mut Cursor::new(&bytes))
                .is_err()
        );
        // Header verification cannot establish the integrity of the payload.
        bytes[header] ^= 1;
        let layout = verify(&bytes).unwrap();
        let mut out = [0.];
        layout
            .read_channel(&mut Cursor::new(&bytes), 0, 0, &mut out, &mut [0; 3])
            .unwrap();
        assert_ne!(out[0], 0.);
    }
}
