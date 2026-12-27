// SPDX-License-Identifier: GPL-3.0-or-later
//! Local FFmpeg + ffprobe acceptance tests on synthetic signals only.
#![cfg(target_os = "linux")]
use daw_lab_audio::wave::{
    Encoding, WaveLayout,
    delivery::{Codec, Quality, encode_set},
    resample::output_frames,
    writer::{Spec, WaveWriter},
};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

const ALL: [Codec; 4] = [Codec::Flac, Codec::Opus, Codec::Mp3, Codec::Vorbis];

fn fixture(path: &Path, rate: u32, channels: u16, frames: u64, encoding: Encoding) -> Vec<f32> {
    let n = usize::from(channels);
    let pcm: Vec<_> = (0..frames as usize * n)
        .map(|i| {
            let t = (i / n) as f64 / f64::from(rate);
            let f = if i % n == 0 { 373. } else { 2039. };
            let signal = 0.46 * (std::f64::consts::TAU * f * t).sin()
                + 0.1 * (std::f64::consts::TAU * (f * 1.713) * t).sin();
            signal as f32
        })
        .collect();
    let spec = Spec {
        rate,
        channels,
        frames,
        encoding,
        time_reference: Some(1u64 << 40),
        tpdf_seed: None,
    };
    let mut file = File::create_new(path).unwrap();
    let mut writer = WaveWriter::new(&mut file, spec).unwrap();
    writer.write_interleaved(&pcm).unwrap();
    writer.finish().unwrap();
    let mut file = File::open(path).unwrap();
    let layout = WaveLayout::inspect(&mut file).unwrap();
    let mut exact = vec![0.; pcm.len()];
    layout
        .read_interleaved(&mut file, 0, &mut exact, &mut vec![0; pcm.len() * 4])
        .unwrap();
    exact
}

fn decode(path: &Path) -> Vec<f32> {
    let output = Command::new("/usr/bin/ffmpeg")
        .env_clear()
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-xerror",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(path)
        .args(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stdout.len().is_multiple_of(4));
    output
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&s| f32::from_le_bytes(s))
        .collect()
}

#[test]
fn formats_channels_rates_profiles_and_actual_gapless_duration() {
    for (quality, encoding, channels, rate, frames) in [
        (Quality::Compact, Encoding::I16, 1, 44100, 44113),
        (Quality::Standard, Encoding::I24, 2, 48000, 48013),
        (Quality::High, Encoding::I24, 2, 44100, 88217),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("- исходник ; не тег.wav");
        let out = dir.path().join("готовый набор");
        let input = fixture(&source, rate, channels, frames, encoding);
        // An INFO tag after the PCM must neither reach the encoder as extra
        // samples nor leak into output tags or file names.
        let mut wav = fs::read(&source).unwrap();
        wav.extend(b"LIST");
        wav.extend(28u32.to_le_bytes());
        wav.extend(b"INFOINAM");
        wav.extend(16u32.to_le_bytes());
        wav.extend(b"forbidden-title\0");
        let body = wav.len() as u32 - 8;
        wav[4..8].copy_from_slice(&body.to_le_bytes());
        fs::write(&source, &wav).unwrap();
        let report = encode_set(&source, &out, &ALL, quality).unwrap();
        assert_eq!(fs::read(&source).unwrap(), wav);
        assert_eq!(
            (report.rate, report.channels, report.frames, report.quality),
            (rate, channels, frames, quality)
        );
        assert_eq!(report.outputs.len(), 4);
        assert!(report.directory_synced);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&out).unwrap().count(), 5);
        let table = fs::read_to_string(out.join("report.tsv")).unwrap();
        assert_eq!(table.lines().count(), 5);
        assert!(table.lines().all(|l| l.split('\t').count() == 20));
        assert!(!table.contains("исходник"));
        assert!(!serde_json::to_string(&report).unwrap().contains("исходник"));
        for (item, codec) in report.outputs.iter().zip(ALL) {
            assert_eq!(item.codec, codec);
            assert!(table.contains(item.filename));
            let path = out.join(item.filename);
            assert_eq!(fs::metadata(&path).unwrap().len(), item.bytes);
            let tags = Command::new("/usr/bin/ffprobe")
                .env_clear()
                .args([
                    "-loglevel",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-show_entries",
                    "stream_tags:format_tags",
                    "-of",
                    "json",
                ])
                .arg(&path)
                .output()
                .unwrap();
            assert!(tags.status.success());
            let text = String::from_utf8(tags.stdout).unwrap();
            assert!(text.contains("Radour") && text.contains(item.album));
            assert!(!text.contains("time_reference") && !text.contains("forbidden-title"));
            let actual = decode(&path);
            let hz = if codec == Codec::Opus { 48000 } else { rate };
            let count = output_frames(frames, rate, hz).unwrap();
            assert_eq!(
                (item.rate, item.channels, item.frames),
                (hz, channels, count)
            );
            assert_eq!(actual.len(), count as usize * usize::from(channels));
            assert_eq!(
                item.file_bps,
                (item.bytes * 8 * u64::from(hz) + count / 2) / count
            );
            assert_eq!(item.lossless_verified, codec == Codec::Flac);
            if codec == Codec::Flac {
                assert_eq!(input, actual);
            } else {
                // Check alignment and channel order against the original time
                // function, including 44.1 kHz to 48 kHz Opus conversion.
                for ch in 0..usize::from(channels) {
                    let f = if ch == 0 { 373. } else { 2039. };
                    let mut dot = 0.;
                    let mut power = 0.;
                    let mut reference = 0.;
                    for (n, &x) in actual[ch..]
                        .iter()
                        .step_by(usize::from(channels))
                        .enumerate()
                    {
                        let time = n as f64 / f64::from(hz);
                        let y = 0.46 * (std::f64::consts::TAU * f * time).sin()
                            + 0.1 * (std::f64::consts::TAU * (f * 1.713) * time).sin();
                        dot += f64::from(x) * y;
                        power += f64::from(x).powi(2);
                        reference += y * y;
                    }
                    let corr = dot / (power * reference).sqrt();
                    assert!(corr > 0.97, "{codec:?} ch={ch} correlation {corr}");
                }
            }
            eprintln!(
                "{quality:?} {codec:?} Hz={hz} ch={channels} frames={count} bytes={} bps={} stream={:?} skip={}",
                item.bytes, item.file_bps, item.stream_bps, item.skip_samples
            );
        }
    }
}

#[test]
fn float32_lossy_original_silence_and_short_packets() {
    for (i, n) in [1024, 4096, 12345, 49001].into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.wav");
        let out = dir.path().join("folder");
        fixture(&source, 44100, 1, n, Encoding::F32);
        if i % 2 == 0 {
            let mut bytes = fs::read(&source).unwrap();
            let start = bytes.len() - n as usize * 4;
            bytes[start..].fill(0);
            fs::write(&source, bytes).unwrap();
        }
        let report = encode_set(&source, &out, &ALL[1..], Quality::Standard)
            .unwrap_or_else(|e| panic!("{n} frames: {e}"));
        assert_eq!(report.outputs.len(), 3);
        assert_eq!(report.bits, 32);
        assert_eq!(
            report.outputs[0].frames,
            output_frames(n, 44100, 48000).unwrap()
        );
        for track in &report.outputs[1..] {
            assert_eq!(track.frames, n);
        }
    }
}

#[test]
fn bad_sources_formats_and_destinations_do_not_publish_any_files() {
    assert_eq!("flac".parse::<Codec>().unwrap(), Codec::Flac);
    assert_eq!("opus".parse::<Codec>().unwrap(), Codec::Opus);
    assert_eq!("mp3".parse::<Codec>().unwrap(), Codec::Mp3);
    assert_eq!("vorbis".parse::<Codec>().unwrap(), Codec::Vorbis);
    for name in ["", "ogg", "FLAC", "-i", "mp3,opus"] {
        assert!(name.parse::<Codec>().is_err());
    }
    for (name, q) in [
        ("compact", Quality::Compact),
        ("standard", Quality::Standard),
        ("high", Quality::High),
    ] {
        assert_eq!(name.parse::<Quality>().unwrap(), q);
    }
    assert!("quiet".parse::<Quality>().is_err());
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.wav");
    let out = dir.path().join("exports");
    let quality = Quality::default();
    let rejected = |formats: &[Codec]| {
        assert!(encode_set(&source, &out, formats, quality).is_err());
        assert!(!out.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    };
    fs::write(&source, b"not a WAV or a playlist").unwrap();
    rejected(&ALL);
    File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_len((2 << 30) + 1)
        .unwrap();
    rejected(&ALL);
    fs::remove_file(&source).unwrap();
    for (rate, channels) in [(96000, 1), (44100, 6)] {
        fixture(&source, rate, channels, 1223, Encoding::I16);
        rejected(&ALL);
        fs::remove_file(&source).unwrap();
    }
    fixture(&source, 48000, 1, 4096, Encoding::F32);
    rejected(&ALL);
    rejected(&[]);
    rejected(&[Codec::Mp3, Codec::Mp3]);
    let mut bytes = fs::read(&source).unwrap();
    let start = bytes.len() - 4;
    for x in [f32::NAN, f32::INFINITY, 1.00001, -1.01] {
        bytes[start..].copy_from_slice(&x.to_le_bytes());
        fs::write(&source, &bytes).unwrap();
        rejected(&[Codec::Mp3]);
    }
    fs::remove_file(&source).unwrap();
    fixture(&source, 48000, 1, 1223, Encoding::I16);
    let unchanged = fs::read(&source).unwrap();
    assert!(
        matches!(encode_set(&source,&source,&ALL,quality),Err(e) if e.kind()==ErrorKind::AlreadyExists)
    );
    fs::create_dir(&out).unwrap();
    let sentinel = out.join("untouched");
    fs::write(&sentinel, b"same").unwrap();
    assert_eq!(
        encode_set(&source, &out, &ALL, quality).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(sentinel).unwrap(), b"same");
    let link = dir.path().join("link");
    symlink(&source, &link).unwrap();
    let batch = dir.path().join("batch");
    assert!(encode_set(&link, &batch, &ALL, quality).is_err());
    let parent = dir.path().join("alias");
    symlink(&out, &parent).unwrap();
    assert!(encode_set(&source, &parent.join("new"), &ALL, quality).is_err());
    let dangling = dir.path().join("dangling");
    symlink(&batch, &dangling).unwrap();
    assert_eq!(
        encode_set(&source, &dangling, &ALL, quality)
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert!(!batch.exists());
    assert_eq!(fs::read(&source).unwrap(), unchanged);
    assert_eq!(fs::read_dir(out).unwrap().count(), 1);
}

#[test]
fn tiny_flac_and_uncompensated_lossy_tails() {
    for encoding in [Encoding::I16, Encoding::I24] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("single.wav");
        fixture(&source, 44100, 1, 1, encoding);
        let out = dir.path().join("lossless");
        let report = encode_set(&source, &out, &[Codec::Flac], Quality::High).unwrap();
        assert_eq!(report.outputs[0].frames, 1);
        assert!(report.outputs[0].lossless_verified);
        // FFmpeg versions differ on sub-packet inputs. Never publish an
        // untrimmed 47-sample MP3 or a padded Vorbis tail for one frame.
        for codec in [Codec::Mp3, Codec::Vorbis, Codec::Opus] {
            let path = dir.path().join(format!("{codec:?}"));
            match encode_set(&source, &path, &[codec], Quality::Standard) {
                Ok(report) => {
                    let track = &report.outputs[0];
                    assert_eq!(decode(&path.join(track.filename)).len(), 1);
                }
                Err(_) => assert!(!path.exists()),
            }
        }
    }
}
