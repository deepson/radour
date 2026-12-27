// SPDX-License-Identifier: GPL-3.0-or-later
//! Compute all positions from the original BWF clocks. A converted WAV
//! contains a rounded TimeReference and cannot reconstruct those differences.
use super::{Channels, DawResult, Path, Quality, channels, staging};
use daw_lab_audio::wave::{
    WaveLayout,
    resample::{output_frames, time_offsets, time_reference},
};

#[derive(Debug)]
pub(super) struct Stamp {
    name: String,
    raw: u64,
    rate: u32,
    pub(super) width: u16,
    frames: u64,
}

impl Stamp {
    pub(super) fn new(
        name: &str,
        raw: std::io::Result<Option<u64>>,
        rate: u32,
        width: u16,
        frames: u64,
    ) -> Result<Self, String> {
        let raw = raw
            .map_err(|_| format!("{name} · неоднозначная или повреждённая метка BWF"))?
            .ok_or_else(|| format!("{name} · нет метки BWF"))?;
        if raw > i64::MAX as u64 {
            return Err(format!("{name} · неверная позиция BWF"));
        }
        Ok(Self {
            name: name.into(),
            raw,
            rate,
            width,
            frames,
        })
    }

    fn count(&self, mode: Channels) -> u16 {
        if mode == Channels::Split {
            self.width
        } else {
            1
        }
    }
    fn output_rate(&self, rate: u32, quality: Option<Quality>) -> u32 {
        if quality.is_some() { rate } else { self.rate }
    }
    pub(super) fn reserve(
        &self,
        budget: u64,
        rate: u32,
        quality: Option<Quality>,
        mode: Channels,
    ) -> Result<u64, String> {
        let dst = self.output_rate(rate, quality);
        if mode == Channels::Native && self.rate == dst {
            return Ok(budget);
        }
        let spec = channels::derived_spec(
            self.frames,
            self.rate,
            dst,
            self.width,
            mode,
            Some(self.raw),
        )
        .map_err(|_| format!("{} · неверная позиция или длина BWF", self.name))?;
        channels::remaining(budget, &spec, self.count(mode))
            .map_err(|e| format!("{} · {e}", self.name))
    }
}

pub(super) fn read(dir: &Path, names: &[String]) -> DawResult<Vec<Stamp>> {
    names
        .iter()
        .map(|name| {
            let mut file = staging::open(&dir.join(name))?;
            let layout = WaveLayout::inspect(&mut file)
                .map_err(|_| format!("{name} · нужен WAV или RF64 с меткой BWF"))?;
            Ok(Stamp::new(
                name,
                layout.time_reference(&mut file),
                layout.rate(),
                layout.channels(),
                layout.frames(),
            )?)
        })
        .collect()
}

// The limit end + 24 hours applies to each start, not its final sample.
// The whole half-open clip must still fit in the protocol's frame range.
pub(super) fn positions(
    stamps: &[Stamp],
    rate: u32,
    start: i64,
    end: i64,
    anchor: Option<i64>,
    mode: Channels,
    quality: Option<Quality>,
) -> Result<Vec<i64>, String> {
    let count = stamps
        .iter()
        .map(|s| usize::from(s.count(mode)))
        .sum::<usize>();
    if !(1..=16).contains(&count) {
        return Err("Для импорта по BWF нужно от 1 до 16 выходных файлов".into());
    }
    let offsets = if anchor.is_some() {
        let clocks = stamps.iter().map(|s| (s.raw, s.rate)).collect::<Vec<_>>();
        Some(time_offsets(&clocks, rate).map_err(|_| "Неверный интервал BWF")?)
    } else {
        None
    };
    let limit = end.saturating_add(i64::from(rate) * 86400).min(1i64 << 48);
    let mut result = Vec::with_capacity(count);
    for (i, stamp) in stamps.iter().enumerate() {
        let name = &stamp.name;
        let absolute = time_reference(stamp.raw, stamp.rate, rate)
            .map_err(|_| format!("{name} · неверная позиция BWF"))?;
        let at = if let (Some(base), Some(offsets)) = (anchor, &offsets) {
            base.checked_add(offsets[i])
                .ok_or_else(|| format!("{name} · слишком большой интервал BWF"))?
        } else {
            absolute
        };
        if at < start.max(0) || at > limit {
            return Err(format!("{name} · позиция BWF вне допустимых границ сессии"));
        }
        if stamp.frames > u64::from(stamp.rate) * 4 * 3600 {
            return Err(format!("{name} · для импорта нужен отрезок до 4 часов"));
        }
        let frames = output_frames(stamp.frames, stamp.rate, rate)
            .map_err(|_| format!("{name} · неверная частота или длина BWF"))?;
        if frames == 0 {
            return Err(format!(
                "{name} · после пересчёта длина меньше одного сэмпла"
            ));
        }
        // Native SRC can round a fractional final frame up.
        let upper = if quality.is_some() {
            frames
        } else {
            (stamp.frames * u64::from(rate)).div_ceil(u64::from(stamp.rate))
        };
        if upper > (1u64 << 48) - at as u64 {
            return Err(format!("{name} · отрезок BWF выходит за границу шкалы"));
        }
        result.extend(std::iter::repeat_n(at, usize::from(stamp.count(mode))));
    }
    Ok(result)
}

// Compare the entire staged output group before issuing a single engine
// command, including channel expansion and conversion of each individual tag.
pub(super) fn verify(
    originals: &[Stamp],
    dir: &Path,
    names: &[String],
    rate: u32,
    quality: Option<Quality>,
    mode: Channels,
) -> DawResult<()> {
    let outputs = read(dir, names)?;
    let mut actual = outputs.iter();
    for original in originals {
        let dst = original.output_rate(rate, quality);
        let width = if mode == Channels::Native {
            original.width
        } else {
            1
        };
        let length = output_frames(original.frames, original.rate, dst)?;
        let time = time_reference(original.raw, original.rate, dst)? as u64;
        for _ in 0..original.count(mode) {
            let item = actual
                .next()
                .ok_or("Не хватает файлов после обработки BWF")?;
            if (item.rate, item.width, item.frames, item.raw) != (dst, width, length, time) {
                return Err(format!(
                    "{} · метка, частота, каналы или длина BWF изменились",
                    item.name
                )
                .into());
            }
        }
    }
    if actual.next().is_some() {
        return Err("Лишний файл после обработки BWF".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
