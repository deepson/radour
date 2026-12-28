// SPDX-License-Identifier: GPL-3.0-or-later
//! Timestamped interleaved Float32 interchange. The time origin is the DAW timeline.
//! Layout of bext v0: https://tech.ebu.ch/docs/tech/tech3285.pdf
use super::{Path, PathBuf, Result, io};
use std::io::Write;

fn header(rate: u32, frames: u32, at: u64, channels: u16) -> Result<Vec<u8>> {
    let alignment = channels
        .checked_mul(4)
        .filter(|n| (4..=32).contains(n))
        .ok_or(crate::tr("Недопустимое число каналов"))?;
    if !(8000..=384000).contains(&rate)
        || frames == 0
        || frames > (u32::MAX - 660) / u32::from(alignment)
        || at > i64::MAX as u64
    {
        return Err(crate::tr("Недопустимая длина или позиция дубля").into());
    }
    let bytes = frames * u32::from(alignment);
    let mut out = Vec::with_capacity(668);
    out.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
    out.extend_from_slice(&18_u32.to_le_bytes());
    out.extend_from_slice(&3_u16.to_le_bytes()); // WAVE_FORMAT_IEEE_FLOAT
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(alignment)).to_le_bytes());
    out.extend_from_slice(&alignment.to_le_bytes());
    out.extend_from_slice(&32_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(b"fact");
    out.extend_from_slice(&4_u32.to_le_bytes());
    out.extend_from_slice(&frames.to_le_bytes());
    let mut bext = [0u8; 602];
    bext[..12].copy_from_slice(b"DAW Lab take");
    bext[256..263].copy_from_slice(b"DAW Lab");
    bext[338..346].copy_from_slice(&at.to_le_bytes());
    out.extend_from_slice(b"bext");
    out.extend_from_slice(&(bext.len() as u32).to_le_bytes());
    out.extend_from_slice(&bext);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    let chunk_size = out.len() as u32 - 8 + bytes;
    out[4..8].copy_from_slice(&chunk_size.to_le_bytes());
    Ok(out)
}

pub fn export(src: &Path, at: u64, rate: u32, raw: usize, trim: usize) -> Result<PathBuf> {
    let folder = src.parent().ok_or(crate::tr("Нет папки дубля"))?;
    export_into(src, folder, at, rate, raw, trim)
}

pub fn export_into(
    src: &Path,
    folder: &Path,
    at: u64,
    rate: u32,
    raw: usize,
    trim: usize,
) -> Result<PathBuf> {
    export_channels(&[src.to_owned()], folder, at, rate, raw, trim)
}

// A capture from a native multichannel track uses one file per port.
// Only publish an interleaved recovery when *all* source lengths agree.
pub fn export_channels(
    sources: &[PathBuf],
    folder: &Path,
    at: u64,
    rate: u32,
    raw: usize,
    trim: usize,
) -> Result<PathBuf> {
    let channels = u16::try_from(sources.len())?;
    if !(1..=8).contains(&channels) || trim >= raw {
        return Err(crate::tr("Проверьте длину и каналы дубля").into());
    }
    let mut readers = Vec::new();
    for src in sources {
        let input = crate::ardour::pcm::Reader::recording(src, rate)?;
        if input.mono_length()? != raw {
            return Err(crate::tr("Не совпадают параметры входного дубля").into());
        }
        readers.push(input);
    }
    let frames = u32::try_from(raw - trim)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    {
        let mut writer = io::BufWriter::new(temp.as_file_mut());
        writer.write_all(&header(rate, frames, at, channels)?)?;
        let mut offset = trim;
        while offset < raw {
            let mut chunks = Vec::with_capacity(readers.len());
            let n = (raw - offset).min(crate::ardour::pcm::BLOCK as usize);
            for reader in &mut readers {
                let chunk = reader.read(offset as u64)?;
                if chunk.len() != n || chunk.iter().any(|f| !f.is_finite()) {
                    return Err(crate::tr("Обрыв или некорректный отсчёт дубля").into());
                }
                chunks.push(chunk);
            }
            for i in 0..n {
                for chunk in &chunks {
                    writer.write_all(&chunk[i].to_le_bytes())?;
                }
            }
            offset += n;
        }
        writer.flush()?;
    }
    temp.as_file().sync_all()?;
    let check = hound::WavReader::open(temp.path())?;
    if check.duration() != frames
        || check.spec()
            != (hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            })
    {
        return Err(crate::tr("Ошибка проверки WAV").into());
    }
    drop(check);
    let path = folder.join(format!("Take-{at}.wav"));
    temp.persist_noclobber(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integer_pair_crosses_the_decode_block_without_a_gap_or_gain_change() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let paths = [tmp.path().join("l.wav"), tmp.path().join("r.wav")];
        let raw = 65543;
        for (src, bits) in paths.iter().zip([16, 24]) {
            let mut writer = hound::WavWriter::create(
                src,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48000,
                    bits_per_sample: bits,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for i in 0..raw {
                let v = ((i % 65536) as i32 - 32768) << (bits - 16);
                writer.write_sample(v)?;
            }
            writer.finalize()?;
        }
        let path = export_channels(&paths, tmp.path(), 45, 48000, raw, 5)?;
        let mut reader = hound::WavReader::open(path)?;
        assert_eq!(reader.duration(), (raw - 5) as u32);
        let mut samples = reader.samples::<f32>();
        for i in 5..raw {
            let expected = ((i % 65536) as f32 - 32768.) / 32768.;
            assert_eq!(samples.next().unwrap()?, expected);
            assert_eq!(samples.next().unwrap()?, expected);
        }
        assert!(samples.next().is_none());
        Ok(())
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn incomplete_riff_keeps_its_original_and_never_appears_as_a_shorter_take() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("interrupted.wav");
        let mut data = header(48000, 10, 0, 1)?;
        data.extend([0; 32]);
        std::fs::write(&src, &data)?;
        assert!(export(&src, 123, 48000, 8, 0).is_err());
        assert_eq!(std::fs::read(src)?, data);
        assert!(!tmp.path().join("Take-123.wav").exists());
        Ok(())
    }
    #[test]
    fn timestamp_has_both_words_and_float_payload_matches_after_alignment() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("input.wav");
        let mut f = hound::WavWriter::create(
            &raw,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        let data = [0.1_f32, -0.6, 0.2, 0., 1.5, -0.125];
        for v in data {
            f.write_sample(v).unwrap();
        }
        f.finalize().unwrap();
        let at = (1_u64 << 32) + 16939;
        let path = export(&raw, at, 48000, 6, 2).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let pos = bytes.windows(4).position(|w| w == b"bext").unwrap() + 8 + 338;
        assert_eq!(&bytes[pos..pos + 8], at.to_le_bytes());
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8,
            bytes.len()
        );
        let samples = hound::WavReader::open(path)
            .unwrap()
            .samples::<f32>()
            .collect::<hound::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(samples, &data[2..]);
        assert!(export(&raw, at, 48000, 6, 2).is_err());
        assert!(export(&raw, 1, 48000, 6, 6).is_err());
        assert!(export(&raw, 1, 44100, 6, 1).is_err());
        assert!(export(&raw, 1, 48000, 5, 1).is_err());
        assert!(header(48000, 1, u64::MAX, 1).is_err());
    }
}
