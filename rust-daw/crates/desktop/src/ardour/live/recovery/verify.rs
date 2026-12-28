// SPDX-License-Identifier: GPL-3.0-or-later
use super::{DawResult, Path, PathBuf, fs};
use crate::ardour::pcm::{BLOCK, Reader};
use daw_lab_audio::wave::{Encoding, WaveLayout};
use std::io::Read;

pub(super) struct Saved {
    pub path: PathBuf,
    pub frames: Option<usize>,
    pub warning: Option<&'static str>,
    pub inputs: Vec<PathBuf>,
    pub trim: usize,
    pub at: u64,
    pub rate: u32,
}

// libsndfile can return the declared prefix while more PCM is physically
// present. Check RIFF/RF64/Wave64 chunk bounds including alignment bytes
// via the shared parser. A manual copy can still retain the readable part.
pub(super) fn declared(path: &Path, frames: usize, rate: u32) -> DawResult<bool> {
    let mut file = fs::File::open(path)?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    if !matches!(&magic, b"RIFF" | b"RF64" | b"riff") {
        return Ok(true);
    }
    match WaveLayout::inspect(&mut file) {
        Ok(layout)
            if layout.channels() == 1
                && layout.rate() == rate
                && layout.frames() == frames as u64 =>
        {
            Ok(true)
        }
        Ok(_) => Err(crate::tr("Разная длина или параметры исходных каналов").into()),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e.into()),
    }
}

impl Saved {
    pub fn verify(&self) -> DawResult<()> {
        if !self.path.symlink_metadata()?.is_file() {
            return Err(crate::tr("Проверьте файл восстановленного дубля").into());
        }
        let Some(frames) = self.frames else {
            let mut input = fs::File::open(&self.inputs[0])?;
            let mut saved = fs::File::open(&self.path)?;
            let mut remaining = input.metadata()?.len();
            if remaining != saved.metadata()?.len() {
                return Err(crate::tr("Изменилась длина MIDI-дубля").into());
            }
            let mut a = [0u8; 16384];
            let mut b = [0u8; 16384];
            while remaining > 0 {
                let n = remaining.min(a.len() as u64) as usize;
                input.read_exact(&mut a[..n])?;
                saved.read_exact(&mut b[..n])?;
                if a[..n] != b[..n] {
                    return Err(crate::tr("Не удалось проверить сохранённый MIDI-дубль").into());
                }
                remaining -= n as u64;
            }
            return Ok(());
        };
        let mut file = fs::File::open(&self.path)?;
        let layout = WaveLayout::inspect(&mut file)?;
        if layout.rate() != self.rate
            || layout.frames() != frames as u64
            || layout.encoding() != Encoding::F32
            || usize::from(layout.channels()) != self.inputs.len()
            || layout.time_reference(&mut file)? != Some(self.at)
        {
            return Err(crate::tr("Не совпадают каналы, длина или позиция BWF").into());
        }
        let mut readers = self
            .inputs
            .iter()
            .map(|p| Reader::recording(p, self.rate))
            .collect::<Result<Vec<_>, _>>()?;
        let mut samples = hound::WavReader::open(&self.path)?.into_samples::<f32>();
        for pos in (0..frames).step_by(BLOCK as usize) {
            let n = (frames - pos).min(BLOCK as usize);
            let rows = readers
                .iter_mut()
                .map(|reader| reader.read((self.trim + pos) as u64))
                .collect::<Result<Vec<_>, _>>()?;
            if rows.iter().any(|r| r.len() != n) {
                return Err(crate::tr("Длина входного канала изменилась").into());
            }
            for i in 0..n {
                for row in &rows {
                    let actual = samples.next().ok_or(crate::tr("Недописан BWF"))??;
                    if actual.to_bits() != row[i].to_bits() {
                        return Err(
                            crate::tr("Звук в сохранённом BWF не совпадает с исходным").into()
                        );
                    }
                }
            }
        }
        if samples.next().is_some() {
            return Err(crate::tr("Лишние отсчёты BWF").into());
        }
        Ok(())
    }
}

pub(super) fn midi(src: &Path, bytes: &[u8]) -> DawResult<Option<&'static str>> {
    let smf = daw_lab_core::midi::PianoRoll::read(bytes).map_err(|_| {
        crate::i18n::message(
            "Незавершённый MIDI-файл оставлен без изменений в {}",
            &[format_args!("{}", src.display())],
        )
    })?;
    let mut musical = false;
    // PianoRoll visits tracks in order, including their EOT events.
    // Match repeated pitches per channel, including zero-velocity off
    // and the MIDI channel modes that close all keys on a channel.
    let mut active = [[0u32; 128]; 16];
    let mut incomplete = false;
    smf.visit_events(|_, _, data| {
        if incomplete {
            return;
        }
        if data == [0xff, 0x2f, 0] {
            incomplete = active.as_flattened().iter().any(|&n| n > 0);
            return;
        }
        let Some(&status) = data.first() else {
            return;
        };
        musical |= (0x80..0xf0).contains(&status);
        if let &[_, key, value] = data {
            let channel = &mut active[usize::from(status & 15)];
            match status & 0xf0 {
                0x90 if value != 0 => channel[usize::from(key)] += 1,
                0x80 | 0x90 => {
                    let n = &mut channel[usize::from(key)];
                    *n = n.saturating_sub(1);
                }
                0xb0 if matches!(key, 120 | 123..=127) => channel.fill(0),
                _ => {}
            }
        }
    });
    let warning = incomplete.then_some(crate::tr(
        "В MIDI остались незавершённые ноты. Проверьте вручную",
    ));
    if !musical {
        return Err(crate::tr(
            "В незавершённом дубле нет MIDI-событий. Исходник и журнал сохранены",
        )
        .into());
    }

    Ok(warning)
}
