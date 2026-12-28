// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-09. Only a native file chooser may stage an external file.
use super::DawResult;
use rustix::fs::{Mode, OFlags, open};
use std::fs;
use std::io::Read;
use std::path::Path;

pub(super) fn stage(project: &Path, src: &Path) -> DawResult<String> {
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| {
            !n.starts_with('.')
                && (5..=200).contains(&n.len())
                && !n.chars().any(|c| c.is_control() || c == ':' || c == '\\')
                && [".scl", ".kbm"]
                    .iter()
                    .any(|ext| n.to_ascii_lowercase().ends_with(ext))
        })
        .ok_or(crate::tr("Выберите SCL или KBM"))?;
    let input = fs::File::from(open(
        src,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let meta = input.metadata()?;
    if !meta.is_file() || !(1..=16_384).contains(&meta.len()) {
        return Err(crate::tr("Нужен обычный файл Scala до 16 КиБ").into());
    }
    let dir = project.with_file_name("Import");
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err(crate::tr("Папка Import недоступна").into());
    }
    let dest = dir.join(name);
    if src != dest {
        let mut staged = tempfile::NamedTempFile::new_in(&dir)?;
        if std::io::copy(&mut input.take(meta.len() + 1), &mut staged)? != meta.len() {
            return Err(crate::tr("Размер файла Scala изменился").into());
        }
        staged.as_file().sync_all()?;
        staged
            .persist_noclobber(dest)
            .map_err(|_| crate::tr("В Import уже есть такой файл или папка недоступна"))?;
    }
    Ok(name.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_small_local_scala_files_without_replacing_existing_imports() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Demo.ardour");
        let src = tmp.path().join("Строй.SCL");
        let dest = tmp.path().join("Import/Строй.SCL");
        let data = b"Demo\n1\n2/1\n";
        fs::write(&src, data).unwrap();
        assert_eq!(stage(&file, &src).unwrap(), "Строй.SCL");
        assert_eq!(stage(&file, &dest).unwrap(), "Строй.SCL");
        fs::write(&src, "changed").unwrap();
        assert!(stage(&file, &src).is_err());
        assert_eq!(fs::read(dest).unwrap(), data);
        for name in [".A.scl", "A:2.KBM", "file.mid"] {
            let path = tmp.path().join(name);
            fs::write(&path, data).unwrap();
            assert!(stage(&file, &path).is_err());
        }
        let huge = tmp.path().join("huge.kbm");
        fs::write(&huge, vec![1; 16_385]).unwrap();
        assert!(stage(&file, &huge).is_err());
        #[cfg(unix)]
        {
            let link = tmp.path().join("Link.scl");
            std::os::unix::fs::symlink(src, &link).unwrap();
            assert!(stage(&file, &link).is_err());
        }
    }
}
