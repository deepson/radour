// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::wave::{
    Encoding, WaveLayout,
    resample::time_reference,
    writer::{Spec, WaveWriter},
};
use std::io::{Cursor, ErrorKind};

const START: u64 = (1 << 40) + 19001;
const PCM: [f32; 4] = [0.5, -1., -0.25, 1.5];

fn wav(at: Option<u64>) -> Vec<u8> {
    let mut output = Vec::new();
    let mut writer = WaveWriter::new(
        &mut output,
        Spec {
            rate: 44100,
            channels: 2,
            frames: 2,
            encoding: Encoding::F32,
            time_reference: at,
            tpdf_seed: None,
        },
    )
    .unwrap();
    writer.write_interleaved(&PCM).unwrap();
    writer.finish().unwrap();
    output
}

fn size(data: &mut [u8]) {
    let n = data.len() as u32 - 8;
    data[4..8].copy_from_slice(&n.to_le_bytes());
}

fn find(file: &[u8], name: &[u8; 4]) -> usize {
    file.windows(4).position(|w| w == name).unwrap()
}

// A small RF64 using the same fixed-size ds64 as the recording worker.
fn rf64(mut riff: Vec<u8>) -> Vec<u8> {
    let data = find(&riff, b"data");
    riff[data + 4..data + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut file = b"RF64\xff\xff\xff\xffWAVEds64".to_vec();
    file.extend(28u32.to_le_bytes());
    file.extend((riff.len() as u64 + 36 - 8).to_le_bytes());
    file.extend(16u64.to_le_bytes());
    file.extend(2u64.to_le_bytes());
    file.extend(0u32.to_le_bytes());
    file.extend(&riff[12..]);
    file
}

fn append(file: &mut Vec<u8>, body: &[u8]) {
    file.extend(b"bext");
    file.extend((body.len() as u32).to_le_bytes());
    file.extend(body);
    if body.len() % 2 == 1 {
        file.push(0);
    }
    size(file);
}

fn verify(file: Vec<u8>, expected: Result<Option<u64>, ErrorKind>) {
    let mut input = Cursor::new(file);
    let layout = WaveLayout::inspect(&mut input).unwrap();
    for _ in 0..2 {
        assert_eq!(
            layout.time_reference(&mut input).map_err(|e| e.kind()),
            expected
        );
        let mut out = [0.; 4];
        layout
            .read_interleaved(&mut input, 0, &mut out, &mut [0; 16])
            .unwrap();
        assert_eq!(out, PCM);
    }
}

#[test]
fn absent_zero_and_unsigned_origins_are_distinct() {
    for at in [None, Some(0), Some(START), Some(i64::MAX as u64 - 2)] {
        let file = wav(at);
        verify(file.clone(), Ok(at));
        verify(rf64(file), Ok(at));
    }
    for version in [0u16, 1, 2] {
        let mut file = wav(None);
        let mut body = [0; 613];
        body[338..346].copy_from_slice(&u64::MAX.to_le_bytes());
        body[346..348].copy_from_slice(&version.to_le_bytes());
        body[602..].copy_from_slice(b"A=PCM,F=48\n");
        append(&mut file, &body);
        verify(file.clone(), Ok(Some(u64::MAX)));
        verify(rf64(file), Ok(Some(u64::MAX)));
    }
}

#[test]
fn capture_reservation_and_bad_metadata_do_not_hide_playable_samples() {
    let mut take = wav(Some(START));
    let mut reservation = b"JUNK".to_vec();
    reservation.extend(28u32.to_le_bytes());
    reservation.extend([0; 28]);
    take.splice(12..12, reservation);
    size(&mut take);
    verify(take, Ok(Some(START)));

    let invalid = Err(ErrorKind::InvalidData);
    for n in [0, 1, 338, 345, 346, 348, 601] {
        let mut file = wav(None);
        append(&mut file, &vec![0; n]);
        verify(file.clone(), invalid);
        verify(rf64(file), invalid);
    }
    let mut version = wav(Some(START));
    let pos = find(&version, b"bext") + 8 + 346;
    version[pos..pos + 2].copy_from_slice(&3u16.to_le_bytes());
    verify(version, invalid);
    for second in [START, 0] {
        let mut duplicate = wav(Some(START));
        let mut other = [0; 602];
        other[338..346].copy_from_slice(&second.to_le_bytes());
        append(&mut duplicate, &other);
        verify(duplicate.clone(), invalid);
        verify(rf64(duplicate), invalid);
    }
}

#[test]
fn malformed_container_or_changed_bext_cannot_return_a_stale_timestamp() {
    let original = wav(Some(START));
    let header = find(&original, b"bext");
    let mut invalid = original.clone();
    invalid[header + 4..header + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(WaveLayout::inspect(&mut Cursor::new(invalid)).is_err());

    let mut input = Cursor::new(original);
    let layout = WaveLayout::inspect(&mut input).unwrap();
    input.get_mut()[header] = b'X';
    assert!(layout.time_reference(&mut input).is_err());
    input.get_mut()[header] = b'b';
    input.get_mut().truncate(header + 8 + 601);
    assert_eq!(
        layout.time_reference(&mut input).unwrap_err().kind(),
        ErrorKind::UnexpectedEof
    );
}

#[test]
fn position_conversion_uses_exact_integers_and_signed_timeline_bounds() {
    for (at, src, dst, result) in [
        (0, 44100, 48000, 0),
        (1, 96000, 48000, 1),
        (3, 96000, 48000, 2),
        (START, 44100, 48000, 1196747370642),
        ((1u64 << 53) + 1, 44100, 48000, 9803754290874550),
        ((1u64 << 62) + 7, 48000, 44100, 4236986529430162643),
        (i64::MAX as u64, 48000, 48000, i64::MAX),
    ] {
        assert_eq!(time_reference(at, src, dst).unwrap(), result);
    }
    for (at, src, dst) in [
        (0, 0, 48000),
        (0, 44100, 384001),
        (i64::MAX as u64 + 1, 48000, 48000),
        (u64::MAX, 384000, 8000),
        (i64::MAX as u64, 44100, 48000),
        (i64::MAX as u64, 8000, 384000),
        (u64::MAX, 96000, 48000),
        (u64::MAX, 8000, 384000),
    ] {
        assert!(time_reference(at, src, dst).is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn independent_ffmpeg_bwf_origins_survive_rate_conversion_and_new_export() {
    use daw_lab_audio::wave::resample::{Quality, Resampler};
    use std::{
        fs::File,
        io::Write,
        process::{Command, Stdio},
    };
    let dir = tempfile::tempdir().unwrap();
    for mode in ["never", "always"] {
        let path = dir.path().join(format!("{mode}.wav"));
        let mut child = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-threads",
                "1",
                "-filter_threads",
                "1",
                "-f",
                "f32le",
                "-ar",
                "44100",
                "-ac",
                "2",
                "-i",
                "pipe:0",
                "-c:a",
                "pcm_f32le",
                "-metadata",
                &format!("time_reference={START}"),
                "-write_bext",
                "1",
                "-rf64",
                mode,
                "-n",
            ])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let data: Vec<_> = PCM.into_iter().flat_map(f32::to_le_bytes).collect();
        child.stdin.take().unwrap().write_all(&data).unwrap();
        assert!(child.wait().unwrap().success());
        let mut input = File::open(&path).unwrap();
        let layout = WaveLayout::inspect(&mut input).unwrap();
        let at = layout.time_reference(&mut input).unwrap().unwrap();
        assert_eq!(at, START);
        let mut pcm = [0.; 4];
        layout
            .read_interleaved(&mut input, 0, &mut pcm, &mut [0; 16])
            .unwrap();
        assert_eq!(pcm, PCM);

        let converted = time_reference(at, layout.rate(), 48000).unwrap();
        let out = dir.path().join(format!("{mode}-converted.wav"));
        let mut writer = WaveWriter::new(
            File::create_new(&out).unwrap(),
            Spec {
                rate: 48000,
                channels: 2,
                frames: 2,
                encoding: Encoding::F32,
                time_reference: Some(converted as u64),
                tpdf_seed: None,
            },
        )
        .unwrap();
        let mut src = Resampler::new(44100, 48000, 2, Quality::High).unwrap();
        src.process(&pcm, |samples| writer.write_interleaved(samples))
            .unwrap();
        assert_eq!(
            src.finish(|samples| writer.write_interleaved(samples))
                .unwrap(),
            2
        );
        writer.finish().unwrap();
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "format_tags=time_reference",
                "-of",
                "json",
            ])
            .arg(&out)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let json: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(json["format"]["tags"]["time_reference"], "1196747370642");
    }
}
