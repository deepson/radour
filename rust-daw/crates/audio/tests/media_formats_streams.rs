// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic fixtures on the host's local FFmpeg installation.
#![cfg(target_os = "linux")]
use daw_lab_audio::wave::{
    Encoding, WaveLayout,
    streams::{extract, probe},
    writer::{Spec, WaveWriter},
};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

fn lists_fd_input(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .take_while(|line| *line != "Output:")
        .skip_while(|line| *line != "Input:")
        .any(|line| line == "fd")
}

fn fd_input(program: &str) -> bool {
    Command::new(program)
        .env_clear()
        .args(["-hide_banner", "-protocols"])
        .output()
        .is_ok_and(|list| {
            list.status.success() && (lists_fd_input(&list.stdout) || lists_fd_input(&list.stderr))
        })
}

fn tools_available() -> bool {
    static FD: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| fd_input("/usr/bin/ffmpeg") && fd_input("/usr/bin/ffprobe"));
    if !*FD {
        eprintln!("Skipping external stream fixture without FFmpeg and ffprobe fd input");
    }
    *FD
}

#[test]
fn fd_must_be_an_exact_entry_in_the_input_section() {
    assert!(lists_fd_input(
        b"Supported file protocols:\nInput:\n  fd\nOutput:\n  pipe\n"
    ));
    assert!(lists_fd_input(b"Input:\r\n  file\r\n  fd\r\n"));
    assert!(!lists_fd_input(b"Input:\n  pipe\nOutput:\n  fd\n"));
    assert!(!lists_fd_input(b"fd\nInput:\n  fd2\nOutput:\n  file\n"));
    assert!(!lists_fd_input(b"Output:\n  fd\n"));
    assert!(!lists_fd_input(b"fd\n"));
}

fn ffmpeg(dir: &Path, args: &[&str]) {
    let output = Command::new("/usr/bin/ffmpeg")
        .current_dir(dir)
        .env_clear()
        .args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-n",
            "-threads",
            "1",
            "-filter_threads",
            "1",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn movie(dir: &Path, name: &str, codec: &str) {
    ffmpeg(
        dir,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=black:s=64x64:r=10:d=1.5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=441:sample_rate=44100:duration=1.0003",
            "-itsoffset",
            "0.25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=672:sample_rate=48000:duration=1.0003",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "mpeg4",
            "-threads:v",
            "1",
            "-c:a",
            codec,
            "-metadata:s:a:0",
            "language=rus",
            "-metadata:s:a:1",
            "language=eng",
            "-metadata:s:a:0",
            "title=Тон один",
            "-metadata:s:a:1",
            "title=Delayed",
            "-metadata:s:a:1",
            "handler_name=Delayed",
            "-disposition:a:0",
            "0",
            "-disposition:a:1",
            "default",
            name,
        ],
    );
}

fn read(path: &Path, rate: u32, channels: u16, frames: u64) -> Vec<f32> {
    let mut file = File::open(path).unwrap();
    let layout = WaveLayout::inspect(&mut file).unwrap();
    assert_eq!(
        (
            layout.rate(),
            layout.channels(),
            layout.frames(),
            layout.encoding()
        ),
        (rate, channels, frames, Encoding::F32)
    );
    assert_eq!(layout.time_reference(&mut file).unwrap(), None);
    let mut samples = vec![0.; frames as usize * usize::from(channels)];
    layout
        .read_interleaved(
            &mut file,
            0,
            &mut samples,
            &mut vec![0; frames as usize * usize::from(channels) * 4],
        )
        .unwrap();
    samples
}

fn strength(samples: &[f32], rate: u32, frequency: f64) -> f64 {
    let mut re = 0.;
    let mut im = 0.;
    for (i, &sample) in samples.iter().enumerate() {
        let phase = std::f64::consts::TAU * frequency * i as f64 / f64::from(rate);
        re += f64::from(sample) * phase.cos();
        im += f64::from(sample) * phase.sin();
    }
    re.hypot(im) * 2. / samples.len() as f64
}

#[test]
fn absolute_stream_indices_distinct_tones_titles_offsets_and_codec_delay() {
    if !tools_available() {
        return;
    }
    for (name, codec) in [("два тона.mkv", "flac"), ("tracks.mp4", "aac")] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        movie(dir, name, codec);
        let source = dir.join(name);
        let before = fs::read(&source).unwrap();
        let list = probe(&source).unwrap();
        assert_eq!(list.streams.len(), 2);
        let first = &list.streams[0];
        let second = &list.streams[1];
        assert_eq!((first.index, second.index), (1, 2));
        assert_eq!(first.language.as_deref(), Some("rus"));
        assert_eq!(second.language.as_deref(), Some("eng"));
        assert_eq!(second.title.as_deref(), Some("Delayed"));
        assert!(!first.is_default && second.is_default);
        assert_eq!(first.start_frames, Some(0));
        if codec == "flac" {
            assert_eq!(first.title.as_deref(), Some("Тон один"));
            assert_eq!(second.start_frames, Some(12000));
        }
        let missing = dir.join("invalid.wav");
        for bad in [0, 3, u32::MAX] {
            assert_eq!(
                extract(&source, bad, &missing).unwrap_err().kind(),
                ErrorKind::InvalidInput
            );
            assert!(!missing.exists());
        }
        for (index, rate, target, other) in [(2, 48000, 672., 441.), (1, 44100, 441., 672.)] {
            let path = dir.join(format!("{index}.wav"));
            let report = extract(&source, index, &path).unwrap();
            assert!(report.directory_synced);
            assert_eq!(report.stream.index, index);
            assert_eq!(report.stream.codec, codec);
            assert_eq!(report.stream.decoder.as_deref(), Some(codec));
            assert_eq!((report.stream.rate, report.stream.channels), (rate, 1));
            if codec == "flac" {
                assert_eq!(report.frames, if index == 1 { 44113 } else { 48014 });
            } else {
                assert_eq!(report.stream.duration_frames, Some(report.frames));
                if index == 1 {
                    assert_eq!(report.skip_samples, 1024);
                }
            }
            assert_eq!(report.bytes, fs::metadata(&path).unwrap().len());
            let pcm = read(&path, rate, 1, report.frames);
            let level = strength(&pcm, rate, target);
            assert!((0.105..0.145).contains(&level), "{name} {index} {level}");
            assert!(strength(&pcm, rate, other) < 0.002);
            assert_eq!(
                extract(&source, index, &path).unwrap_err().kind(),
                ErrorKind::AlreadyExists
            );
            eprintln!("{}", serde_json::to_string(&report).unwrap());
        }
        assert_eq!(before, fs::read(&source).unwrap());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
    }
}

#[test]
fn one_page_vorbis_opus_gapless_mp3_and_flac() {
    if !tools_available() {
        return;
    }
    for (name, encoder, codec, skip) in [
        ("one.ogg", "libvorbis", "vorbis", 128),
        ("two.opus", "libopus", "opus", 312),
        ("three.mp3", "libmp3lame", "mp3", 1105),
        ("four.flac", "flac", "flac", 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        ffmpeg(
            dir.path(),
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=173:sample_rate=48000:duration=0.25",
                "-c:a",
                encoder,
                name,
            ],
        );
        let path = dir.path().join("export.wav");
        let source = dir.path().join(name);
        let report = extract(&source, 0, &path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.stream.codec, codec);
        assert_eq!(report.skip_samples, skip);
        assert_eq!(report.frames, 12000);
        let pcm = read(&path, 48000, 1, 12000);
        let correlation = pcm
            .iter()
            .enumerate()
            .map(|(i, &s)| f64::from(s) * (std::f64::consts::TAU * 173. * i as f64 / 48000.).sin())
            .sum::<f64>()
            * 2.
            / 12000.;
        assert!(
            (0.105..0.145).contains(&correlation),
            "{name} {correlation}"
        );
        eprintln!("{}", serde_json::to_string(&report).unwrap());
    }
}

#[test]
fn untouched_float_channels_and_headroom() {
    if !tools_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let spec = Spec {
        rate: 48000,
        channels: 2,
        frames: 4099,
        encoding: Encoding::F32,
        time_reference: None,
        tpdf_seed: None,
    };
    let mut writer = WaveWriter::new(
        File::create_new(dir.path().join("source.wav")).unwrap(),
        spec,
    )
    .unwrap();
    let original: Vec<_> = (0..spec.frames * 2)
        .map(|i| match i % 5 {
            0 => -0.,
            1 => 1.5,
            2 => -2.,
            3 => 0.5,
            _ => i as f32 / 12345.,
        })
        .collect();
    writer.write_interleaved(&original).unwrap();
    writer.finish().unwrap();
    ffmpeg(
        dir.path(),
        &[
            "-protocol_whitelist",
            "file",
            "-i",
            "source.wav",
            "-map",
            "0:a:0",
            "-c:a",
            "copy",
            "stereo.mka",
        ],
    );
    let path = dir.path().join("out.wav");
    let report = extract(&dir.path().join("stereo.mka"), 0, &path).unwrap();
    let pcm = read(&path, spec.rate, spec.channels, spec.frames);
    assert_eq!(report.frames, spec.frames);
    for (a, b) in pcm.iter().zip(original) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

#[test]
fn unsupported_inputs_links_playlists_and_truncation_cannot_publish() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("request.mkv");
    let out = dir.path().join("bad.wav");
    for bytes in [
        &b"#EXTM3U\n#EXTINF:3,track\nother.mp3\n"[..],
        &b"ffconcat version 1.0\nfile 'other'\n"[..],
        &b"OggS\0garbage\0\0\0"[..],
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(probe(&path).is_err());
        assert!(extract(&path, 0, &out).is_err());
        assert!(!out.exists());
    }
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len((16 << 30) + 1)
        .unwrap();
    assert!(probe(&path).is_err());
    fs::remove_file(&path).unwrap();
    if !tools_available() {
        return;
    }
    movie(dir.path(), "request.mkv", "flac");
    let link = dir.path().join("alias");
    symlink(&path, &link).unwrap();
    assert!(probe(&link).is_err());
    assert!(extract(&link, 1, &out).is_err());
    assert_eq!(
        extract(&path, 1, &link).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    let size = path.metadata().unwrap().len();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(size / 2)
        .unwrap();
    assert!(extract(&path, 1, &out).is_err());
    assert!(!out.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn vorbis_overlap_and_end_granule_match_libsndfile_for_every_sample() {
    if !tools_available() {
        return;
    }
    use std::ffi::c_void;
    use std::os::fd::AsRawFd;
    #[repr(C)]
    #[derive(Default)]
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
        fn sf_readf_float(handle: *mut c_void, buffer: *mut f32, frames: i64) -> i64;
        fn sf_close(handle: *mut c_void) -> i32;
    }
    let mut total = 0;
    let mut max_error = 0f32;
    for (rate, channels, frames) in [
        (8000, 1, 120),
        (16000, 2, 16338),
        (22050, 1, 12000),
        (44100, 1, 44438),
        (48000, 2, 12000),
        (96000, 1, 96338),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let source = dir.join("audio.ogg");
        ffmpeg(
            dir,
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency=317:sample_rate={rate}:duration=2"),
                "-af",
                &format!("atrim=end_sample={frames}"),
                "-ac",
                &channels.to_string(),
                "-c:a",
                "libvorbis",
                "audio.ogg",
            ],
        );
        let out = dir.join("audio.wav");
        let report = extract(&source, 0, &out).unwrap();
        assert_eq!(report.frames, frames);
        let actual = read(&out, rate, channels, frames);
        let mut reference = vec![0.; actual.len()];
        let file = File::open(source).unwrap();
        let mut info = Info::default();
        // SAFETY: libsndfile borrows the live descriptor. Check dimensions
        // before passing a buffer containing space for all interleaved frames.
        unsafe {
            let handle = sf_open_fd(file.as_raw_fd(), 0x10, &mut info, 0);
            assert!(!handle.is_null());
            assert_eq!(
                (info.rate, info.channels, info.frames),
                (rate as i32, i32::from(channels), frames as i64)
            );
            assert_eq!(
                sf_readf_float(handle, reference.as_mut_ptr(), info.frames),
                info.frames
            );
            assert_eq!(sf_close(handle), 0);
        }
        total += actual.len();
        for (i, (a, b)) in actual.into_iter().zip(reference).enumerate() {
            let error = (a - b).abs();
            assert!(error < 0.000002, "Vorbis {rate} sample {i} error {error}");
            max_error = max_error.max(error);
        }
    }
    eprintln!("Vorbis vs libsndfile: {total} samples, maximum absolute error {max_error}");
}
