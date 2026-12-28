// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan the entire batch before copying or decoding. A path is only a
//! locator. Recheck both the object we opened and the name the user chose.
use super::{DawResult, LIMIT, Path, PathBuf, allowed, demuxer, fs};
use std::io::{self, Read};

pub(super) fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    if !a.is_file() || !b.is_file() || a.len() != b.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev()
            && a.ino() == b.ino()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }
    #[cfg(not(unix))]
    matches!((a.modified(), b.modified()), (Ok(old), Ok(now)) if old == now)
}

pub(super) fn open(path: &Path) -> io::Result<fs::File> {
    // Do not follow a newly substituted symlink or block on a FIFO.
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        let flags =
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::NOCTTY;
        Ok(fs::File::from(open(path, flags, Mode::empty())?))
    }
    #[cfg(not(unix))]
    fs::File::open(path)
}

pub(super) struct Input<'a> {
    pub path: &'a Path,
    pub leaf: String,
    pub decode: Option<(String, &'static str)>,
    stamp: fs::Metadata,
}

impl Input<'_> {
    pub fn copy(&self, dir: &Path, pinned: Option<fs::File>) -> DawResult<()> {
        let mut input = match pinned {
            Some(file) => file,
            None => open(self.path)?,
        };
        if !same_file(&self.stamp, &input.metadata()?) {
            return Err(crate::tr("Исходник изменился. Выберите его заново").into());
        }
        let mut output = fs::File::create_new(dir.join(&self.leaf))?;
        let n = io::copy(&mut input.by_ref().take(self.stamp.len() + 1), &mut output)?;
        if n != self.stamp.len() || !same_file(&self.stamp, &input.metadata()?) {
            return Err(crate::tr("Файл изменился во время копирования").into());
        }
        // Delayed allocation failures can arrive after the final write.
        output.sync_data()?;
        if output.metadata()?.len() != n {
            return Err(crate::tr("Неполная временная копия").into());
        }
        Ok(())
    }

    pub fn check(&self) -> DawResult<()> {
        if !same_file(&self.stamp, &self.path.symlink_metadata()?) {
            return Err(crate::tr("Исходник изменился при подготовке импорта").into());
        }
        Ok(())
    }
}

pub(super) fn plan(files: &[PathBuf]) -> DawResult<(u64, Vec<Input<'_>>)> {
    let mut total = 0;
    let mut entries = Vec::new();
    let mut names = std::collections::HashSet::new();
    for (i, path) in files.iter().enumerate() {
        let name = path
            .file_name()
            .and_then(|p| p.to_str())
            .filter(|s| allowed(s))
            .ok_or(crate::tr(
                "Нужно имя аудио или MIDI без разделителей пути, до 128 байт",
            ))?;
        let stamp = path.symlink_metadata()?;
        if !stamp.is_file() || stamp.len() == 0 || stamp.len() > LIMIT - total {
            return Err(crate::tr("Нужны непустые обычные файлы суммарно до 2 ГиБ").into());
        }
        total += stamp.len();
        let leaf = if names.contains(name) {
            format!("{}-{name}", i + 1)
        } else {
            name.to_owned()
        };
        if !allowed(&leaf) || !names.insert(leaf.clone()) {
            return Err(
                crate::tr("Для копий с одинаковым именем нужны разные короткие имена").into(),
            );
        }
        let decode = if let Some(format) = demuxer(&leaf) {
            let stem = Path::new(&leaf)
                .file_stem()
                .and_then(|p| p.to_str())
                .ok_or(crate::tr("Неверное имя"))?;
            let wave = format!("{}-{stem}.wav", i + 1);
            if !allowed(&wave) || !names.insert(wave.clone()) {
                return Err(crate::tr("Переименуйте файл для преобразования в WAV").into());
            }
            Some((wave, format))
        } else {
            None
        };
        entries.push(Input {
            path,
            stamp,
            leaf,
            decode,
        });
    }
    Ok((total, entries))
}

#[cfg(test)]
mod tests;
