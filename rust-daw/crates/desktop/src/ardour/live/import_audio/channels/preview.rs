// SPDX-License-Identifier: GPL-3.0-or-later
//! Header inspection on the worker. Pin the exact source set until staging
//! finishes, including while the import command is waiting in the queue.
use super::super::placement::{self, Stamp};
#[cfg(target_os = "linux")]
use super::super::streams::Source;
use super::{Channels, DawResult, Input, LIMIT, Quality, supported};
use std::path::PathBuf;

pub struct Preview {
    pub min: u16,
    pub max: u16,
    pub total: usize,
    stamps: Result<Vec<Stamp>, String>,
    budget: u64,
    rate: u32,
    start: i64,
    end: i64,
    sources: Vec<(PathBuf, Source)>,
}

impl Preview {
    pub fn inspect(paths: &[PathBuf], rate: u32, start: i64, end: i64) -> DawResult<Self> {
        if !(1..=16).contains(&paths.len()) {
            return Err(crate::tr("Выберите от одного до 16 файлов").into());
        }
        let mut result = Self {
            min: u16::MAX,
            max: 0,
            total: 0,
            stamps: Ok(vec![]),
            budget: LIMIT,
            rate,
            start,
            end,
            sources: vec![],
        };
        for path in paths {
            if !supported(path) {
                return Err(crate::tr("Выберите PCM или FLAC").into());
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| super::super::short_name(n))
                .ok_or(crate::tr("Нужно короткое имя файла без разделителей пути"))?;
            let source = Source::open(path).map_err(|_| {
                crate::i18n::message(
                    "{name} · нужен обычный локальный файл без ссылок",
                    &[format_args!("{name}")],
                )
            })?;
            let file = source.cursor()?;
            result.budget = result
                .budget
                .checked_sub(file.metadata()?.len())
                .ok_or(crate::tr("Размер партии превышает 2 ГиБ"))?;
            let mut input = Input::inspect(path, file).map_err(|e| format!("{name} · {e}"))?;
            // A missing or malformed stamp must never invalidate a usable
            // channel preview or ordinary placement at the playhead.
            if let Ok(stamps) = &mut result.stamps {
                match Stamp::new(
                    name,
                    input.reference(),
                    input.rate,
                    input.width,
                    input.frames,
                ) {
                    Ok(stamp) => stamps.push(stamp),
                    Err(message) => result.stamps = Err(message),
                }
            }
            result.min = result.min.min(input.width);
            result.max = result.max.max(input.width);
            result.total += usize::from(input.width);
            result.sources.push((path.clone(), source));
        }
        result.check(paths)?;
        Ok(result)
    }

    // Display one position per source. Send one per output after splitting.
    pub fn preview_origins(
        &self,
        mode: Channels,
        anchor: Option<i64>,
        quality: Option<Quality>,
    ) -> Result<Vec<i64>, String> {
        self.origins(mode, anchor, quality, Channels::Native)
    }
    pub(in super::super) fn expected_origins(
        &self,
        mode: Channels,
        anchor: Option<i64>,
        quality: Option<Quality>,
    ) -> Result<Vec<i64>, String> {
        self.origins(mode, anchor, quality, mode)
    }
    fn origins(
        &self,
        mode: Channels,
        anchor: Option<i64>,
        quality: Option<Quality>,
        expansion: Channels,
    ) -> Result<Vec<i64>, String> {
        let stamps = self.stamps.as_ref().map_err(Clone::clone)?;
        let positions = placement::positions(
            stamps, self.rate, self.start, self.end, anchor, expansion, quality,
        )?;
        stamps.iter().try_fold(self.budget, |budget, stamp| {
            stamp.reserve(budget, self.rate, quality, mode)
        })?;
        Ok(positions)
    }

    pub(in super::super) fn cursor(
        &self,
        index: usize,
        path: &std::path::Path,
    ) -> DawResult<std::fs::File> {
        use std::io::Seek;
        let (_, source) = self
            .sources
            .get(index)
            .filter(|(original, _)| original == path)
            .ok_or(crate::tr("Порядок файлов изменился"))?;
        let mut input = source.cursor()?;
        input.rewind()?;
        Ok(input)
    }

    pub fn check(&self, paths: &[PathBuf]) -> DawResult<()> {
        if self.sources.len() != paths.len() {
            return Err(crate::tr("Набор файлов изменился").into());
        }
        for ((original, source), path) in self.sources.iter().zip(paths) {
            if path != original {
                return Err(crate::tr("Порядок файлов изменился").into());
            }
            source.check(path)?;
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
struct Source {
    file: std::fs::File,
    stamp: std::fs::Metadata,
}

#[cfg(not(target_os = "linux"))]
impl Source {
    fn open(path: &std::path::Path) -> DawResult<Self> {
        let stamp = path.symlink_metadata()?;
        if !stamp.is_file() {
            return Err(crate::tr("Нужен обычный файл").into());
        }
        Ok(Self {
            file: std::fs::File::open(path)?,
            stamp,
        })
    }
    fn cursor(&self) -> DawResult<std::fs::File> {
        Ok(self.file.try_clone()?)
    }
    fn check(&self, path: &std::path::Path) -> DawResult<()> {
        let now = path.symlink_metadata()?;
        if !super::super::staging::same_file(&self.stamp, &now) {
            return Err(crate::tr("Файл изменился. Выберите его заново").into());
        }
        Ok(())
    }
}
