// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan the entire set before creating any derived WAV. Keep the same
//! resampler and BWF mapping for grouped, split and single-channel imports.
use super::{DawResult, LIMIT, Path, Quality, allowed, fs};
use daw_lab_audio::wave::{
    Encoding, WaveLayout,
    resample::{Resampler, output_frames, time_reference},
    writer::{Container, Spec, WaveWriter},
};
use std::io;

mod preview;
pub use preview::Preview;

const PAGE: usize = 4096;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Channels {
    #[default]
    Native,
    Split,
    /// Physical channel, numbered from one in both the UI and the file name.
    Mono(u16),
}

fn flac(path: &Path) -> bool {
    cfg!(unix)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
}

pub fn supported(path: &Path) -> bool {
    super::pcm_path(path) || flac(path)
}

enum Reader {
    Wave(fs::File, WaveLayout),
    #[cfg(unix)]
    Flac(Box<daw_lab_audio::wave::flac::FlacReader>),
}

struct Input {
    reader: Reader,
    width: u16,
    frames: u64,
    rate: u32,
}

impl Input {
    fn inspect(path: &Path, mut file: fs::File) -> DawResult<Self> {
        #[cfg(unix)]
        if flac(path) {
            let audio = daw_lab_audio::wave::flac::FlacReader::open(&file).map_err(|_| {
                crate::tr("Нужен FLAC 16 или 24 бит с известной длиной, до 8 каналов")
            })?;
            return Ok(Self {
                width: audio.channels(),
                frames: audio.frames(),
                rate: audio.rate(),
                reader: Reader::Flac(Box::new(audio)),
            });
        }
        let wave = WaveLayout::inspect(&mut file)
            .map_err(|_| crate::tr("Для обработки каналов нужен поддерживаемый PCM или FLAC"))?;
        Ok(Self {
            width: wave.channels(),
            frames: wave.frames(),
            rate: wave.rate(),
            reader: Reader::Wave(file, wave),
        })
    }

    fn reference(&mut self) -> io::Result<Option<u64>> {
        match &mut self.reader {
            Reader::Wave(file, wave) => wave.time_reference(file),
            #[cfg(unix)]
            Reader::Flac(_) => Ok(None),
        }
    }

    fn read(
        &mut self,
        channel: Option<u16>,
        at: u64,
        out: &mut [f32],
        scratch: &mut [u8],
    ) -> io::Result<()> {
        match &mut self.reader {
            Reader::Wave(file, wave) => match channel {
                Some(c) => wave.read_channel(file, c, at, out, scratch),
                None => wave.read_interleaved(file, at, out, scratch),
            },
            #[cfg(unix)]
            Reader::Flac(audio) => match channel {
                Some(c) => audio.read_channel(c, at, out),
                None => audio.read_interleaved(at, out),
            },
        }
    }
}

// Use the same dimensions, rounding and header for preflight and rendering.
pub(super) fn derived_spec(
    frames: u64,
    src: u32,
    dst: u32,
    channels: u16,
    mode: Channels,
    time: Option<u64>,
) -> io::Result<Spec> {
    Ok(Spec {
        rate: dst,
        channels: if mode == Channels::Native {
            channels
        } else {
            1
        },
        frames: output_frames(frames, src, dst)?,
        encoding: Encoding::F32,
        time_reference: time
            .map(|at| time_reference(at, src, dst))
            .transpose()?
            .map(|at| at as u64),
        tpdf_seed: None,
    })
}

pub(super) fn remaining(budget: u64, spec: &Spec, count: u16) -> DawResult<u64> {
    let bytes = spec
        .file_bytes()?
        .checked_mul(u64::from(count))
        .ok_or(crate::tr("Размер WAV"))?;
    budget
        .checked_sub(bytes)
        .ok_or_else(|| crate::tr("Размер временных файлов превысит 2 ГиБ").into())
}

struct Plan {
    input: Input,
    channel: Option<u16>,
    spec: Spec,
    names: Vec<String>,
}

impl Plan {
    fn write(mut self, dir: &Path, quality: Quality) -> DawResult<()> {
        let mut files = self
            .names
            .iter()
            .map(|name| fs::File::create_new(dir.join(name)))
            .collect::<io::Result<Vec<_>>>()?;
        self.stream(quality, &mut files)?;
        for mut file in files {
            // A successful buffered write can still report delayed allocation
            // failure at sync. Verify on the same descriptor before importing.
            file.sync_data()?;
            self.spec.verify_header(Container::Wav, &mut file)?;
        }
        Ok(())
    }

    fn stream(&mut self, quality: Quality, sinks: &mut [impl io::Write]) -> DawResult<()> {
        let mut writers = sinks
            .iter_mut()
            .map(|file| WaveWriter::new(file, self.spec))
            .collect::<io::Result<Vec<_>>>()?;
        let channels = if self.channel.is_some() {
            1
        } else {
            self.input.width
        };
        let mut converter = Resampler::new(self.input.rate, self.spec.rate, channels, quality)?;
        let mut samples = vec![0.0; PAGE * usize::from(channels)];
        let mut scratch = match &self.input.reader {
            Reader::Wave(_, wave) => {
                vec![0; wave.scratch_bytes(PAGE).ok_or(crate::tr("Размер блока"))?]
            }
            #[cfg(unix)]
            Reader::Flac(_) => vec![],
        };
        let mut mono = Vec::with_capacity(PAGE);
        let mut emit = |pcm: &[f32]| -> io::Result<()> {
            let width = writers.len();
            if width == 1 {
                return writers[0].write_interleaved(pcm);
            }
            for (index, writer) in writers.iter_mut().enumerate() {
                mono.clear();
                mono.extend(pcm.chunks_exact(width).map(|row| row[index]));
                writer.write_interleaved(&mono)?;
            }
            Ok(())
        };
        let mut at = 0;
        while at < self.input.frames {
            let n = (self.input.frames - at).min(PAGE as u64) as usize;
            let block = &mut samples[..n * usize::from(channels)];
            self.input.read(self.channel, at, block, &mut scratch)?;
            converter.process(block, &mut emit)?;
            at += n as u64;
        }
        if converter.finish(emit)? != self.spec.frames {
            return Err(crate::tr("Неполное преобразование частоты").into());
        }
        for writer in writers {
            if writer.finish()?.frames != self.spec.frames {
                return Err(crate::tr("Неполный WAV после обработки каналов").into());
            }
        }
        Ok(())
    }
}

pub fn prepare(
    dir: &Path,
    names: &[String],
    rate: u32,
    quality: Option<Quality>,
    mode: Channels,
) -> DawResult<(Vec<String>, usize)> {
    let mut budget = LIMIT;
    for entry in fs::read_dir(dir)? {
        budget = budget
            .checked_sub(entry?.metadata()?.len())
            .ok_or(crate::tr("Превышен лимит импорта"))?;
    }
    let mut plans = Vec::new();
    let mut output = Vec::new();
    let mut converted = 0;
    for (index, name) in names.iter().enumerate() {
        let path = dir.join(name);
        let mut input =
            Input::inspect(&path, fs::File::open(&path)?).map_err(|e| format!("{name} · {e}"))?;
        let dst = if quality.is_some() { rate } else { input.rate };
        if mode == Channels::Native && dst == input.rate {
            output.push(name.clone());
            continue;
        }
        let channel = match mode {
            Channels::Mono(c) if c == 0 || c > input.width => {
                return Err(crate::i18n::message(
                    "{name} · нет канала {c}, всего каналов {}",
                    &[
                        format_args!("{name}"),
                        format_args!("{c}"),
                        format_args!("{}", input.width),
                    ],
                )
                .into());
            }
            Channels::Mono(c) => Some(c - 1),
            _ => None,
        };
        let count = if mode == Channels::Split {
            input.width
        } else {
            1
        };
        if output.len() + usize::from(count) > 16 {
            return Err(
                crate::tr("После разделения допускается до 16 файлов за один импорт").into(),
            );
        }
        let time = input
            .reference()
            .map_err(|_| crate::tr("Неоднозначная или повреждённая метка BWF"))?;
        let spec = derived_spec(input.frames, input.rate, dst, input.width, mode, time)?;
        budget = remaining(budget, &spec, count)?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(crate::tr("Неверное имя"))?;
        let mut leaves = Vec::new();
        for i in 1..=count {
            let leaf = match mode {
                Channels::Native => format!("{stem}-{}-{dst}.wav", index + 1),
                Channels::Split => format!("{stem}-ch{i:02}.wav"),
                Channels::Mono(n) => format!("{stem}-ch{n:02}.wav"),
            };
            if !allowed(&leaf) || output.contains(&leaf) || dir.join(&leaf).try_exists()? {
                return Err(crate::i18n::message(
                    "{name} · укоротите или измените имя для конвертации",
                    &[format_args!("{name}")],
                )
                .into());
            }
            output.push(leaf.clone());
            leaves.push(leaf);
        }
        converted += usize::from(dst != input.rate);
        plans.push(Plan {
            input,
            channel,
            spec,
            names: leaves,
        });
    }
    for plan in plans {
        plan.write(dir, quality.unwrap_or(Quality::Standard))?;
    }
    Ok((output, converted))
}

#[cfg(test)]
mod tests;
