// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::ardour::live::import_audio::origins;

const FRAMES: usize = PAGE * 2 + 3;

fn fixture(path: &Path, width: u16, rate: u32, at: Option<u64>) -> Vec<f32> {
    let spec = Spec {
        channels: width,
        rate,
        frames: FRAMES as u64,
        encoding: Encoding::F32,
        time_reference: at,
        tpdf_seed: None,
    };
    let mut samples: Vec<_> = (0..FRAMES * usize::from(width))
        .map(|i| (i as i16).wrapping_mul(953) as f32 / 16384.)
        .collect();
    samples[0] = -0.;
    let mut writer = WaveWriter::new(fs::File::create_new(path).unwrap(), spec).unwrap();
    writer.write_interleaved(&samples).unwrap();
    writer.finish().unwrap();
    samples
}

fn read_mono(path: &Path, rate: u32, at: Option<u64>) -> Vec<f32> {
    let mut file = fs::File::open(path).unwrap();
    let wave = WaveLayout::inspect(&mut file).unwrap();
    assert_eq!(wave.time_reference(&mut file).unwrap(), at);
    let mut reader = hound::WavReader::open(path).unwrap();
    let spec = reader.spec();
    assert_eq!(spec.sample_format, hound::SampleFormat::Float);
    assert_eq!((spec.channels, spec.sample_rate), (1, rate));
    reader.samples::<f32>().collect::<Result<_, _>>().unwrap()
}

#[test]
fn three_channels_preserve_exact_bits_and_repeat_the_bwf_origin() {
    for at in [0, (1 << 32) + 444] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let src = dir.join("00-poly.wav");
        let samples = fixture(&src, 3, 48000, Some(at));
        let original = fs::read(&src).unwrap();
        let (names, converted) = prepare(
            dir,
            &["00-poly.wav".into()],
            48000,
            Some(Quality::High),
            Channels::Split,
        )
        .unwrap();
        assert_eq!(converted, 0);
        assert_eq!(
            names,
            ["00-poly-ch01.wav", "00-poly-ch02.wav", "00-poly-ch03.wav"]
        );
        assert_eq!(
            origins(dir, &names, 48000, 0, at as i64 + 48000).unwrap(),
            [at as i64; 3]
        );
        for (c, name) in names.iter().enumerate() {
            let pcm = read_mono(&dir.join(name), 48000, Some(at));
            assert_eq!(pcm.len(), FRAMES);
            for (i, sample) in pcm.iter().enumerate() {
                assert_eq!(
                    sample.to_bits(),
                    samples[3 * i + c].to_bits(),
                    "channel {c}, frame {i}"
                );
            }
        }
        assert_eq!(fs::read(src).unwrap(), original);
    }
}

#[test]
fn same_channel_alone_or_split_uses_one_src_pass_and_one_time_conversion() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("both.wav");
    fixture(&path, 3, 44100, Some(110250));
    fs::copy(&path, dir.join("single.wav")).unwrap();
    let (all, a) = prepare(
        dir,
        &["both.wav".into()],
        48000,
        Some(Quality::High),
        Channels::Split,
    )
    .unwrap();
    let (one, b) = prepare(
        dir,
        &["single.wav".into()],
        48000,
        Some(Quality::High),
        Channels::Mono(2),
    )
    .unwrap();
    assert_eq!((a, b), (1, 1));
    assert_eq!(one, ["single-ch02.wav"]);
    let mono = read_mono(&dir.join(&one[0]), 48000, Some(120000));
    assert_eq!(mono.len(), (FRAMES * 48000 + 22050) / 44100);
    assert_eq!(read_mono(&dir.join(&all[1]), 48000, Some(120000)), mono);
    assert_ne!(read_mono(&dir.join(&all[0]), 48000, Some(120000)), mono);
    assert_eq!(origins(dir, &all, 48000, 0, 480000).unwrap(), [120000; 3]);
}

#[test]
fn validate_every_channel_name_and_size_before_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(&dir.join("a.wav"), 3, 48000, None);
    fixture(&dir.join("b.wav"), 2, 48000, None);
    fixture(&dir.join("c.wav"), 14, 48000, None);
    let prepare_pair =
        |second: &str, mode| prepare(dir, &["a.wav".into(), second.into()], 48000, None, mode);
    assert!(prepare_pair("b.wav", Channels::Mono(0)).is_err());
    let e = prepare_pair("b.wav", Channels::Mono(3)).unwrap_err();
    assert!(e.to_string().contains("b.wav"));
    assert!(prepare_pair("c.wav", Channels::Split).is_err());
    fs::copy(dir.join("a.wav"), dir.join("a.bwf")).unwrap();
    assert!(prepare_pair("a.bwf", Channels::Split).is_err());
    fs::write(dir.join("b-ch02.wav"), b"keep").unwrap();
    assert!(prepare_pair("b.wav", Channels::Split).is_err());
    assert_eq!(fs::read(dir.join("b-ch02.wav")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 5);
    // A sparse placeholder accounts for the bytes remaining in the staging budget.
    let used: u64 = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    fs::File::create_new(dir.join("space"))
        .unwrap()
        .set_len(LIMIT - used - 1)
        .unwrap();
    let e = prepare_pair("b.wav", Channels::Mono(1)).unwrap_err();
    assert!(e.to_string().contains("2 ГиБ"));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 6);
}

#[cfg(unix)]
#[test]
fn poly_flac_16_and_24_keep_physical_order_and_reject_corrupt_input() {
    for bits in [16, 24] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut bytes = vec![];
        let mut input = vec![];
        let scale = 1i32 << (bits - 1);
        for i in 0..FRAMES * 3 {
            let value = (i as i32).wrapping_mul(19391).rem_euclid(2 * scale) - scale;
            bytes.extend_from_slice(&value.to_le_bytes()[..bits / 8]);
            input.push(value as f32 / scale as f32);
        }
        fs::write(dir.join("audio.raw"), bytes).unwrap();
        assert!(
            std::process::Command::new("flac")
                .current_dir(dir)
                .args([
                    "--silent",
                    "--no-padding",
                    "--no-seektable",
                    "--force-raw-format",
                    "--endian=little",
                    "--sign=signed",
                    "--channels=3",
                    "--sample-rate=44100",
                    &format!("--bps={bits}"),
                    "-o",
                    "poly.FLAC",
                    "audio.raw"
                ])
                .status()
                .unwrap()
                .success()
        );
        let src = dir.join("poly.FLAC");
        let original = fs::read(&src).unwrap();
        let (names, count) =
            prepare(dir, &["poly.FLAC".into()], 48000, None, Channels::Split).unwrap();
        assert_eq!((names.len(), count), (3, 0));
        for (ch, name) in names.iter().enumerate() {
            let pcm = read_mono(&dir.join(name), 44100, None);
            assert_eq!(pcm.len(), FRAMES);
            assert!(pcm.iter().enumerate().all(|(i, v)| *v == input[3 * i + ch]));
        }
        fs::copy(&src, dir.join("one.flac")).unwrap();
        let (mono, _) = prepare(dir, &["one.flac".into()], 48000, None, Channels::Mono(3)).unwrap();
        assert_eq!(
            fs::read(dir.join(&names[2])).unwrap(),
            fs::read(dir.join(&mono[0])).unwrap()
        );
        assert_eq!(fs::read(&src).unwrap(), original);
        fs::write(dir.join("bad.flac"), &original[..25]).unwrap();
        assert!(prepare(dir, &["bad.flac".into()], 48000, None, Channels::Split).is_err());
        assert!(!dir.join("bad-ch01.wav").exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn copying_a_channel_uses_the_probed_inode_even_during_a_path_swap() {
    use std::io::Read;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("poly.wav");
    fixture(&path, 3, 48000, None);
    let paths = [path.clone()];
    let preview = Preview::inspect(&paths, 48000, 0, 480000).unwrap();
    preview.check(&paths).unwrap();
    let expected = fs::read(&path).unwrap();
    let replacement = dir.join("new");
    fs::write(&replacement, vec![0; expected.len()]).unwrap();
    fs::rename(&replacement, &path).unwrap();
    let mut actual = vec![];
    preview
        .cursor(0, &path)
        .unwrap()
        .read_to_end(&mut actual)
        .unwrap();
    assert_eq!(actual, expected);
    assert!(preview.cursor(0, &replacement).is_err());
    assert!(preview.cursor(1, &path).is_err());
    assert!(preview.check(&paths).is_err());
}

mod failures;

#[test]
fn preview_origins_match_reopened_wavs_after_rate_conversion_and_split() {
    use crate::ardour::live::import_audio::stage_inputs;
    let original = tempfile::tempdir().unwrap();
    let first = original.path().join("poly.wav");
    let second = original.path().join("mono.wav");
    fixture(&first, 3, 44100, Some(110250));
    fixture(&second, 1, 48000, Some(0));
    let paths = [first, second];
    let preview = Preview::inspect(&paths, 48000, 0, 500000).unwrap();
    assert_eq!(
        preview
            .expected_origins(Channels::Native, None, Some(Quality::High))
            .unwrap(),
        [120000, 0]
    );
    assert_eq!(
        preview
            .expected_origins(Channels::Mono(1), None, Some(Quality::High))
            .unwrap(),
        [120000, 0]
    );
    let expected = preview
        .expected_origins(Channels::Split, None, Some(Quality::High))
        .unwrap();
    assert_eq!(expected, [120000, 120000, 120000, 0]);
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let staged = stage_inputs(dir, &paths, Some(&preview)).unwrap();
    preview.check(&paths).unwrap();
    let (outputs, n) = prepare(dir, &staged, 48000, Some(Quality::High), Channels::Split).unwrap();
    assert_eq!(n, 1);
    assert_eq!(origins(dir, &outputs, 48000, 0, 500000).unwrap(), expected);
    assert!(origins(dir, &outputs, 48000, 1, 500000).is_err());
}
