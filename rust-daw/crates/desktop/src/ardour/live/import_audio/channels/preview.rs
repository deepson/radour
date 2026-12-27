// SPDX-License-Identifier: GPL-3.0-or-later
//! Header inspection on the worker. Pin the exact source set until staging
//! finishes, including while the import command is waiting in the queue.
#[cfg(target_os = "linux")]
use super::super::streams::Source;
use super::{DawResult, Input, LIMIT, supported};
use std::path::PathBuf;

pub struct Preview {
    pub min: u16,
    pub max: u16,
    pub total: usize,
    sources: Vec<(PathBuf, Source)>,
}

impl Preview {
    pub fn inspect(paths: &[PathBuf]) -> DawResult<Self> {
        if !(1..=16).contains(&paths.len()) {
            return Err("Выберите от одного до 16 файлов".into());
        }
        let mut budget = LIMIT;
        let mut result = Self {
            min: u16::MAX,
            max: 0,
            total: 0,
            sources: vec![],
        };
        for path in paths {
            if !supported(path) {
                return Err("Выберите PCM или FLAC".into());
            }
            let source = Source::open(path)
                .map_err(|_| "Проверьте, что это обычный локальный файл без ссылок")?;
            let file = source.cursor()?;
            budget = budget
                .checked_sub(file.metadata()?.len())
                .ok_or("Размер партии превышает 2 ГиБ")?;
            let input = Input::inspect(path, file)?;
            result.min = result.min.min(input.width);
            result.max = result.max.max(input.width);
            result.total += usize::from(input.width);
            result.sources.push((path.clone(), source));
        }
        result.check(paths)?;
        Ok(result)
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
            .ok_or("Порядок файлов изменился")?;
        let mut input = source.cursor()?;
        input.rewind()?;
        Ok(input)
    }

    pub fn check(&self, paths: &[PathBuf]) -> DawResult<()> {
        if self.sources.len() != paths.len() {
            return Err("Набор файлов изменился".into());
        }
        for ((original, source), path) in self.sources.iter().zip(paths) {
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
