// SPDX-License-Identifier: GPL-3.0-or-later
//! Differential test only. The reader in daw-lab-audio has no native codec dependency.
#![cfg(target_os = "linux")]

use daw_lab_audio::wave::{Encoding, WaveLayout};
use std::ffi::c_void;
use std::os::fd::AsRawFd;
use tempfile::NamedTempFile;

#[derive(Default)]
#[repr(C)]
struct Info {
    frames: i64,
    rate: i32,
    channels: i32,
    format: i32,
    sections: i32,
    seekable: i32,
}

#[link(name = "sndfile")]
unsafe extern "C" {
    fn sf_open_fd(fd: i32, mode: i32, info: *mut Info, close_desc: i32) -> *mut c_void;
    fn sf_writef_int(file: *mut c_void, buf: *const i32, frames: i64) -> i64;
    fn sf_writef_double(file: *mut c_void, buf: *const f64, frames: i64) -> i64;
    fn sf_readf_float(file: *mut c_void, buf: *mut f32, frames: i64) -> i64;
    fn sf_seek(file: *mut c_void, at: i64, whence: i32) -> i64;
    fn sf_close(file: *mut c_void) -> i32;
}

// sndfile.h major format, endian and sample type values.
const WAV: i32 = 0x010000;
const AIFF: i32 = 0x020000;
const W64: i32 = 0x0b0000;
const WAVEX: i32 = 0x130000;
const CAF: i32 = 0x180000;
const RF64: i32 = 0x220000;
const LE: i32 = 0x10000000;
const BE: i32 = 0x20000000;

fn signal(i: usize) -> i32 {
    match i % 1019 {
        0 => i32::MIN,
        1 => i32::MAX,
        2 => -1,
        3 => 0,
        4 => 1,
        5 => 256,
        6 => -256,
        _ => (i as i32).wrapping_mul(0x7142_31b7).rotate_left(7),
    }
}

fn write(file: &NamedTempFile, code: i32, frames: usize, rate: i32, channels: usize) {
    let mut info = Info {
        format: code,
        channels: channels as i32,
        rate,
        ..Info::default()
    };
    let samples = 0..frames * channels;
    // SAFETY: SFM_WRITE borrows the open descriptor until sf_close. Each
    // input vector contains all interleaved frames for the requested width.
    unsafe {
        let handle = sf_open_fd(file.as_raw_fd(), 0x20, &mut info, 0);
        assert!(
            !handle.is_null(),
            "write format {code:#x} channels {channels}"
        );
        assert_eq!(info.channels as usize, channels);
        let written = if code & 0xffff >= 6 {
            let pcm: Vec<_> = samples
                .map(|i| match i % 257 {
                    0 => -0.,
                    1 => f64::from(f32::from_bits(1)),
                    2 => 1.0 + 2.0_f64.powi(-24),
                    3 => 1.0 + 2.0_f64.powi(-24) + 2.0_f64.powi(-40),
                    _ => f64::from(signal(i)) / 963_412_853.,
                })
                .collect();
            sf_writef_double(handle, pcm.as_ptr(), frames as i64)
        } else {
            let pcm: Vec<_> = samples.map(signal).collect();
            sf_writef_int(handle, pcm.as_ptr(), frames as i64)
        };
        assert_eq!(sf_close(handle), 0);
        assert_eq!(written, frames as i64);
    }
}

fn compare(code: i32, encoding: Encoding, channels: usize, rate: i32) -> usize {
    // libsndfile counts the even-byte pad in its own 8-bit mono AIFF output.
    let frames = if channels == 1 && matches!(encoding, Encoding::I8 | Encoding::U8) {
        32786
    } else {
        32785
    };
    let file = NamedTempFile::new().unwrap();
    write(&file, code, frames, rate, channels);
    let mut input = file.reopen().unwrap();
    let reference = file.reopen().unwrap();
    let mut info = Info::default();
    // SAFETY: SFM_READ. An independent descriptor remains live through sf_close.
    let handle = unsafe { sf_open_fd(reference.as_raw_fd(), 0x10, &mut info, 0) };
    assert!(!handle.is_null());
    let context = format!("code {code:#x}, {channels} ch, {rate} Hz");
    assert_eq!(
        (info.channels as usize, info.rate, info.frames as usize),
        (channels, rate, frames),
        "{context}"
    );
    let layout = WaveLayout::inspect(&mut input).unwrap_or_else(|e| panic!("{context}: {e}"));
    assert_eq!(
        (
            layout.channels() as usize,
            layout.rate(),
            layout.frames(),
            layout.encoding()
        ),
        (channels, rate as u32, frames as u64, encoding),
        "{context}"
    );
    let mut total = 0;
    let mut expected = vec![0.; frames * channels];
    let mut actual = vec![0.; frames * channels];
    let mut scratch = vec![0; layout.scratch_bytes(frames).unwrap()];
    for (at, count) in [
        (frames - 1, 1),
        (32761, 17),
        (0, frames),
        (4094, 17),
        (1, 257),
        (frames - 8, 8),
        (813, 19),
    ] {
        assert!(at + count <= frames);
        // SAFETY: valid handle and enough output for count * info.channels.
        unsafe {
            assert_eq!(sf_seek(handle, at as i64, 0), at as i64);
            assert_eq!(
                sf_readf_float(handle, expected.as_mut_ptr(), count as i64),
                count as i64
            );
        }
        let n = channels * count;
        layout
            .read_interleaved(&mut input, at as u64, &mut actual[..n], &mut scratch)
            .unwrap();
        for (i, (&a, &b)) in actual[..n].iter().zip(&expected).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{context} at={at} sample {i}");
        }
        for ch in (0..channels).rev() {
            layout
                .read_channel(
                    &mut input,
                    ch as u16,
                    at as u64,
                    &mut actual[..count],
                    &mut scratch,
                )
                .unwrap();
            for (i, sample) in actual[..count].iter().enumerate() {
                let target = expected[i * channels + ch];
                assert_eq!(
                    sample.to_bits(),
                    target.to_bits(),
                    "{context} ch={ch} at={at}+{i} Rust={sample:?} libsndfile={target:?}"
                );
            }
            total += count;
        }
    }
    // SAFETY: last use of the sole reader, before dropping its descriptor.
    assert_eq!(unsafe { sf_close(handle) }, 0);
    total
}

#[test]
fn interleaved_channels_and_random_access_match_libsndfile_bit_for_bit() {
    let mut files = 0;
    let mut samples = 0;
    for (container, types) in [
        (AIFF, &[1, 2, 3, 4, 5, 6, 7][..]),
        (AIFF | LE, &[2, 3, 4]),
        (AIFF | BE, &[2, 3, 4]),
        (CAF, &[1, 2, 3, 4, 6, 7]),
        (CAF | LE, &[1, 2, 3, 4, 6, 7]),
        (W64, &[2, 3, 4, 5, 6, 7]),
        (WAV, &[2, 3, 4, 6, 7]),
        (WAVEX, &[2, 3, 4, 6, 7]),
        (RF64, &[2, 3, 4, 6, 7]),
    ] {
        for &subtype in types {
            let encoding = match subtype {
                1 => Encoding::I8,
                2 => Encoding::I16,
                3 => Encoding::I24,
                4 => Encoding::I32,
                5 => Encoding::U8,
                6 => Encoding::F32,
                7 => Encoding::F64,
                _ => unreachable!(),
            };
            for (channels, rate) in [(1, 44100), (2, 48000), (6, 96000)] {
                samples += compare(container | subtype, encoding, channels, rate);
                files += 1;
            }
        }
    }
    println!("{files} files, {samples} samples equal libsndfile bit for bit");
}

#[test]
fn exports_match_libsndfile_and_ffprobe_including_bwf_and_sparse_rf64() {
    use daw_lab_audio::wave::writer::{Spec, WaveWriter};
    use std::io::{Seek, SeekFrom, Write};
    use std::process::Command;

    let start = (1u64 << 40) + 19001;
    let mut total = 0;
    for (encoding, codec, subtype, width) in [
        (Encoding::I16, "pcm_s16le", 2, 2),
        (Encoding::I24, "pcm_s24le", 3, 3),
        (Encoding::F32, "pcm_f32le", 6, 4),
    ] {
        for (channels, frames, at) in [
            (1u16, 1009u64, None),
            (2, 30, Some(0)),
            (6, 31, Some(start)),
            (1, (1 << 32) + 1, Some(start)),
        ] {
            let spec = Spec {
                encoding,
                rate: 48000,
                channels,
                frames,
                time_reference: at,
                tpdf_seed: None,
            };
            let mut file = NamedTempFile::new().unwrap();
            let large = frames > u64::from(u32::MAX);
            let mut writer = WaveWriter::new(&mut file, spec).unwrap();
            let expected = if large {
                // Use a hole instead of writing a multi-GiB stream. Only
                // the header is from the writer in this boundary case.
                drop(writer);
                let last = file.stream_position().unwrap() + (frames - 1) * width;
                file.as_file().set_len(spec.file_bytes().unwrap()).unwrap();
                file.seek(SeekFrom::Start(last)).unwrap();
                let sample: &[u8] = match encoding {
                    Encoding::I16 => &[0, 64],
                    Encoding::I24 => &[0, 0, 64],
                    Encoding::F32 => &0.5_f32.to_le_bytes(),
                    _ => unreachable!(),
                };
                file.write_all(sample).unwrap();
                vec![0.5]
            } else {
                let samples: Vec<_> = (0..frames as usize * usize::from(channels))
                    .map(|i| {
                        let x = signal(i);
                        match encoding {
                            Encoding::I16 => (x >> 16) as f32 / 32768.,
                            Encoding::I24 => (x >> 8) as f32 / 8388608.,
                            Encoding::F32 if i % 7 == 1 => -0.,
                            _ => x as f32 / 363_118_719.,
                        }
                    })
                    .collect();
                writer.write_interleaved(&samples).unwrap();
                assert_eq!(writer.finish().unwrap().saturated_samples, 0);
                samples
            };
            assert_eq!(
                file.as_file().metadata().unwrap().len(),
                spec.file_bytes().unwrap()
            );
            let mut reader = file.reopen().unwrap();
            let layout = WaveLayout::inspect(&mut reader).unwrap();
            assert_eq!(layout.time_reference(&mut reader).unwrap(), at);
            let reference = file.reopen().unwrap();
            let mut info = Info::default();
            let mut pcm = vec![0.; expected.len()];
            let offset = if large { frames - 1 } else { 0 };
            let count = (frames - offset) as i64;
            // SAFETY: the reader borrows this file descriptor through close.
            // Check the channel layout and size before reading into pcm.
            unsafe {
                let handle = sf_open_fd(reference.as_raw_fd(), 0x10, &mut info, 0);
                assert!(!handle.is_null(), "{spec:?}");
                assert_eq!(
                    (info.rate, info.channels, info.frames),
                    (48000, i32::from(channels), frames as i64),
                    "{spec:?}"
                );
                assert_eq!(info.format & 0xffff, subtype);
                assert_eq!(info.format & 0x0fff0000, if large { RF64 } else { WAV });
                assert_eq!(pcm.len(), count as usize * usize::from(channels));
                assert_eq!(sf_seek(handle, offset as i64, 0), offset as i64);
                assert_eq!(sf_readf_float(handle, pcm.as_mut_ptr(), count), count);
                assert_eq!(sf_close(handle), 0);
            }
            for (a, b) in expected.iter().zip(pcm) {
                assert_eq!(a.to_bits(), b.to_bits(), "{spec:?}");
            }
            let probe = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_name,channels,sample_rate,duration_ts:format_tags=time_reference",
                    "-of",
                    "json",
                ])
                .arg(file.path())
                .output()
                .unwrap();
            assert!(
                probe.status.success(),
                "{spec:?} {}",
                String::from_utf8_lossy(&probe.stderr)
            );
            let json: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
            let stream = &json["streams"][0];
            assert_eq!(stream["codec_name"], codec, "{spec:?}");
            assert_eq!(stream["channels"], channels);
            assert_eq!(stream["sample_rate"], "48000");
            assert_eq!(stream["duration_ts"], frames, "{spec:?}");
            let tag = json["format"]["tags"]["time_reference"].as_str();
            assert_eq!(tag.map(|s| s.parse::<u64>().unwrap()), at, "{spec:?}");
            total += 1;
        }
    }
    println!("{total} independent WAV/BWF/RF64 checks with libsndfile and ffprobe");
}
