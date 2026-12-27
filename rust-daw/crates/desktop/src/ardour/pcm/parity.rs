// SPDX-License-Identifier: GPL-3.0-or-later
use super::{BLOCK, Reader, Source, WaveReader};
use hound::{SampleFormat, WavSpec, WavWriter};

#[test]
fn rust_and_sndfile_keep_each_float_on_block_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input.wav");
    let frames = BLOCK * 2 + 32;
    let mut total = 0;
    for channels in [1u16, 2, 6] {
        for (sample_format, bits) in [
            (SampleFormat::Int, 16),
            (SampleFormat::Int, 24),
            (SampleFormat::Int, 32),
            (SampleFormat::Float, 32),
        ] {
            let mut wav = WavWriter::create(
                &file,
                WavSpec {
                    channels,
                    sample_rate: 48000,
                    bits_per_sample: bits,
                    sample_format,
                },
            )
            .unwrap();
            let mut gen_bits = 0x9E3779B9_u32;
            for i in 0..frames * u64::from(channels) {
                gen_bits ^= gen_bits << 13;
                gen_bits ^= gen_bits >> 17;
                gen_bits ^= gen_bits << 5;
                let sample = match i % 1021 {
                    0 => i32::MIN,
                    1 => i32::MAX,
                    2 => 0,
                    3 => -1,
                    _ => gen_bits as i32,
                };
                if sample_format == SampleFormat::Float {
                    wav.write_sample(if i % 257 == 0 {
                        -0.0
                    } else {
                        sample as f32 / 908765432.
                    })
                    .unwrap();
                } else {
                    wav.write_sample(sample >> (32 - bits)).unwrap();
                }
            }
            wav.finalize().unwrap();
            for channel in 0..channels {
                let src = Source {
                    file: file.clone(),
                    channel,
                    gain: 0.5,
                };
                assert!(WaveReader::open(&src, 44100).is_err());
                let mut reference = Reader::open(&src, 48000).unwrap();
                let mut rust = WaveReader::open(&src, 48000).unwrap();
                assert!(
                    matches!(rust, WaveReader::Pcm { .. }),
                    "{channels} {sample_format:?} {bits}"
                );
                for pos in [frames - 1, 0, BLOCK, BLOCK - 1, 1, BLOCK * 2, 0] {
                    let actual = rust.read(pos).unwrap();
                    let expected = reference.read(pos).unwrap();
                    assert_eq!(actual.len(), expected.len());
                    let diff = actual
                        .iter()
                        .zip(&expected)
                        .position(|(a, b)| a.to_bits() != b.to_bits());
                    assert!(
                        diff.is_none(),
                        "{channel}/{channels} {sample_format:?} {bits} at {pos}+{diff:?}"
                    );
                    total += expected.len();
                }
                assert!(rust.read(frames).is_err());
            }
        }
    }
    println!("PASS {total} waveform samples equal libsndfile bit for bit");
}

#[test]
fn unsupported_pcm_keeps_the_legacy_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("other.wav");
    let mut wav = WavWriter::create(
        &file,
        WavSpec {
            channels: 1,
            sample_rate: 44100,
            bits_per_sample: 8,
            sample_format: SampleFormat::Int,
        },
    )
    .unwrap();
    for val in [-128_i8, 0, 96, 0] {
        wav.write_sample(val).unwrap()
    }
    wav.finalize().unwrap();
    let mut r = WaveReader::open(
        &Source {
            file,
            channel: 0,
            gain: 1.,
        },
        44100,
    )
    .unwrap();
    assert!(matches!(r, WaveReader::Other(_)));
    assert_eq!(r.read(0).unwrap(), [-1., 0., 0.75, 0.]);
}

#[test]
#[ignore = "Requires ffmpeg with FLAC support"]
fn nonsequential_flac_waveforms_keep_channel_order_and_every_bit() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.wav");
    let frames = BLOCK * 4 + 197;
    let mut total = 0;
    for channels in [1u16, 2, 6] {
        for bits in [16, 24] {
            let mut wav = WavWriter::create(
                &input,
                WavSpec {
                    channels,
                    sample_rate: 48000,
                    bits_per_sample: bits,
                    sample_format: SampleFormat::Int,
                },
            )
            .unwrap();
            let mut state = 0x9E3779B9u32;
            for i in 0..frames * u64::from(channels) {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let x = match i % 4093 {
                    0 => i32::MIN,
                    1 => i32::MAX,
                    _ => state as i32,
                };
                wav.write_sample(x >> (32 - bits)).unwrap();
            }
            wav.finalize().unwrap();
            let file = dir.path().join(format!("{bits}-{channels}.flac"));
            assert!(
                std::process::Command::new("ffmpeg")
                    .args(["-nostdin", "-loglevel", "error", "-i"])
                    .arg(&input)
                    .args(["-c:a", "flac", "-frame_size", "192"])
                    .arg(&file)
                    .status()
                    .unwrap()
                    .success()
            );
            for channel in 0..channels {
                let src = Source {
                    file: file.clone(),
                    channel,
                    gain: 1.0,
                };
                let mut reference = Reader::open(&src, 48000).unwrap();
                let mut rust = WaveReader::open(&src, 48000).unwrap();
                assert!(matches!(rust, WaveReader::Flac { .. }));
                for pos in [
                    frames - 1,
                    BLOCK * 2,
                    0,
                    BLOCK - 1,
                    1,
                    BLOCK * 4,
                    BLOCK + 1,
                    0,
                ] {
                    let actual = rust.read(pos).unwrap();
                    let expected = reference.read(pos).unwrap();
                    assert_eq!(actual.len(), expected.len());
                    assert!(
                        actual
                            .iter()
                            .zip(&expected)
                            .all(|(a, b)| a.to_bits() == b.to_bits()),
                        "channel {channel}, offset {pos}"
                    );
                    total += expected.len();
                }
                assert!(rust.read(frames).is_err());
            }
        }
    }
    println!("PASS {total} FLAC waveform samples equal libsndfile bit for bit");
}
