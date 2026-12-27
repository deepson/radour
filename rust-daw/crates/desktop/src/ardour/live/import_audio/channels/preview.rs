// SPDX-License-Identifier: GPL-3.0-or-later
//! Header inspection on the worker. Pin the exact source set until staging
//! finishes, including while the import command is waiting in the queue.
#[cfg(target_os = "linux")]
use super::super::streams::Source;
use super::{Channels, DawResult, Input, LIMIT, supported};
use std::path::PathBuf;

pub struct Preview {
    pub min: u16,
    pub max: u16,
    pub total: usize,
    pub origins: Result<Vec<i64>, String>,
    sources: Vec<(PathBuf, Source, u16)>,
}

impl Preview {
    pub fn inspect(paths: &[PathBuf], rate: u32, start: i64, end: i64) -> DawResult<Self> {
        if !(1..=16).contains(&paths.len()) {
            return Err("Выберите от одного до 16 файлов".into());
        }
        let mut budget = LIMIT;
        let mut result = Self {
            min: u16::MAX,
            max: 0,
            total: 0,
            origins: Ok(vec![]),
            sources: vec![],
        };
        for path in paths {
            if !supported(path) {
                return Err("Выберите PCM или FLAC".into());
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| super::super::short_name(n))
                .ok_or("Нужно короткое имя файла без разделителей пути")?;
            let source = Source::open(path)
                .map_err(|_| format!("{name} · нужен обычный локальный файл без ссылок"))?;
            let file = source.cursor()?;
            budget = budget
                .checked_sub(file.metadata()?.len())
                .ok_or("Размер партии превышает 2 ГиБ")?;
            let mut input = Input::inspect(path, file).map_err(|e| format!("{name} · {e}"))?;
            // A missing or malformed stamp must never invalidate a usable
            // channel preview or ordinary placement at the playhead.
            if let Ok(positions) = &mut result.origins {
                match super::super::origin(name, input.reference(), input.rate, rate, start, end) {
                    Ok(at) => positions.push(at),
                    Err(message) => result.origins = Err(message),
                }
            }
            result.min = result.min.min(input.width);
            result.max = result.max.max(input.width);
            result.total += usize::from(input.width);
            result.sources.push((path.clone(), source, input.width));
        }
        result.check(paths)?;
        Ok(result)
    }

    pub(in super::super) fn expected_origins(&self, mode: Channels) -> DawResult<Vec<i64>> {
        let origins = self.origins.as_ref().map_err(|e| e.to_owned())?;
        if mode != Channels::Split {
            return Ok(origins.clone());
        }
        Ok(origins
            .iter()
            .zip(&self.sources)
            .flat_map(|(&at, (_, _, width))| std::iter::repeat_n(at, usize::from(*width)))
            .collect())
    }

    pub(in super::super) fn cursor(
        &self,
        index: usize,
        path: &std::path::Path,
    ) -> DawResult<std::fs::File> {
        use std::io::Seek;
        let (_, source, _) = self
            .sources
            .get(index)
            .filter(|(original, _, _)| original == path)
            .ok_or("Порядок файлов изменился")?;
        let mut input = source.cursor()?;
        input.rewind()?;
        Ok(input)
    }

    pub fn check(&self, paths: &[PathBuf]) -> DawResult<()> {
        if self.sources.len() != paths.len() {
            return Err("Набор файлов изменился".into());
        }
        for ((original, source, _), path) in self.sources.iter().zip(paths) {
            if path != original {
                return Err("Порядок файлов изменился".into());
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
            return Err("Нужен обычный файл".into());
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
        if !now.is_file()
            || self.stamp.len() != now.len()
            || self.stamp.modified()? != now.modified()?
        {
            return Err("Файл изменился. Выберите его заново".into());
        }
        Ok(())
    }
}
