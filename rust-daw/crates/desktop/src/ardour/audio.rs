// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline dry preview. No Ardour scripts, plugin instantiation or audio I/O in
//! the GUI render loop. The CPAL callback receives immutable, already mixed PCM.
use super::model::{Region, Session};
use daw_lab_audio::{Pcm, media::Result};
use hound::{SampleFormat, WavReader};
use std::sync::Arc;

const MAX_FRAMES: u64 = 64 * 1024 * 1024;
pub const BIN: usize = 64;
pub struct Clip {
    pcm: Pcm,
    pub peaks: Arc<[(f32, f32)]>,
}
pub struct Audio {
    pub clips: Vec<Option<Clip>>,
    pub missing: usize,
}

fn read_channels(
    region: &Region,
    rate: u32,
    mut sample: impl FnMut(usize, f32, f32),
) -> Result<()> {
    for src in &region.channels {
        let mut reader = WavReader::open(&src.file)?;
        let spec = reader.spec();
        if spec.sample_rate != rate
            || spec.channels > 64
            || spec.channels <= src.channel
            || region.offset + region.frames > u64::from(reader.duration())
        {
            return Err(
                crate::tr("Частота, канал или длина файла не соответствуют региону").into(),
            );
        }
        reader.seek(region.offset.try_into()?)?;

        let width = usize::from(spec.channels);
        let first = usize::from(src.channel);
        let mut add = |samples: &mut dyn Iterator<Item = hound::Result<f32>>| -> Result<()> {
            for index in 0..usize::try_from(region.frames)? {
                let v = samples.next().ok_or(crate::tr("Обрыв WAV"))??;
                if !v.is_finite() || v.abs() > 32. {
                    return Err(crate::tr("Некорректный отсчёт").into());
                }
                sample(index, v, src.gain);
            }
            Ok(())
        };
        match spec.sample_format {
            SampleFormat::Float => add(&mut reader.samples::<f32>().skip(first).step_by(width))?,
            SampleFormat::Int => {
                let divisor = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
                add(&mut reader
                    .samples::<i32>()
                    .skip(first)
                    .step_by(width)
                    .map(|v| v.map(|x| x as f32 / divisor)))?
            }
        }
    }
    Ok(())
}

fn decode(region: &Region, rate: u32) -> Result<Clip> {
    let mut pcm = vec![0f32; region.frames as usize];
    let channels = region.channels.len() as f32;
    read_channels(region, rate, |i, v, g| pcm[i] += v * (g / channels))?;
    let peaks = pcm
        .chunks(BIN)
        .map(|chunk| {
            chunk
                .iter()
                .fold((0f32, 0f32), |(l, h), &v| (l.min(v), h.max(v)))
        })
        .collect();
    Ok(Clip {
        pcm: pcm.into(),
        peaks,
    })
}
impl Audio {
    pub fn load(s: &Session) -> Self {
        let mut budget = MAX_FRAMES;
        let mut clips: Vec<_> = (0..s.regions.len()).map(|_| None).collect();
        let mut missing = clips.len();
        for hidden in [false, true] {
            for t in s.tracks.iter().filter(|t| t.hidden == hidden) {
                for i in t.regions.clone() {
                    let r = &s.regions[i];
                    if r.frames > budget || r.frames == 0 {
                        continue;
                    }
                    budget -= r.frames;
                    match decode(r, s.rate) {
                        Ok(clip) => {
                            clips[i] = Some(clip);
                            missing -= 1
                        }
                        Err(e) => eprintln!("Регион {} · {e}", r.id),
                    }
                }
            }
        }
        Self { clips, missing }
    }
    pub fn mix(&self, s: &Session, solo: Option<usize>) -> Result<Pcm> {
        let mut len = 0;
        let mut used = vec![];
        for (index, t) in s.tracks.iter().enumerate() {
            if solo.map_or(t.muted, |x| x != index) {
                continue;
            }
            for i in t.regions.clone() {
                let r = &s.regions[i];
                if r.state.muted {
                    continue;
                }
                let clip = self.clips[i].as_ref().ok_or_else(|| {
                    crate::i18n::message(
                        "Нет PCM для «{}». Выберите другую дорожку соло",
                        &[format_args!("{}", r.name)],
                    )
                })?;
                let start = s.start(r);
                len = len.max(start + r.frames);
                used.push((start, clip, r.state.gain));
            }
        }
        if len == 0 || len > MAX_FRAMES {
            return Err(
                crate::tr("Нет звучащих регионов или превышен лимит предпрослушивания").into(),
            );
        }
        let mut pcm = vec![0.; len as usize];
        for (start, clip, level) in used {
            for (dest, &x) in pcm[start as usize..].iter_mut().zip(clip.pcm.iter()) {
                *dest += x * level;
            }
        }
        Ok(pcm.into())
    }
}
