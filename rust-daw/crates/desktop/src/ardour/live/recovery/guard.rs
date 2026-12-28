// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline only. A capture journal is also the commit marker used by the
//! native host. Never retire a different log or a changed set of sources.
use super::{DawResult, Mode, Path, PathBuf, Value, fs};
use std::io::Read;

const LOG_LIMIT: u64 = 32 * 1024;

// serde_json::Value normally keeps the last occurrence of a key. Losing
// an earlier path here could turn a damaged journal into a valid-looking
// different take. Reject duplicates in both the root and every lane.
struct Entry(Value);

impl<'de> serde::Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = Entry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(crate::tr("объект журнала записи"))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Entry, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if fields.contains_key(&key) {
                        return Err(serde::de::Error::custom(crate::tr(
                            "Повтор поля в журнале записи",
                        )));
                    }
                    let value = if key == "captures" {
                        let lanes = map.next_value::<Vec<Entry>>()?;
                        Value::Array(lanes.into_iter().map(|lane| lane.0).collect())
                    } else {
                        map.next_value()?
                    };
                    fields.insert(key, value);
                }
                Ok(Entry(Value::Object(fields)))
            }
        }
        decoder.deserialize_map(Object)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
}

impl Stamp {
    fn new(info: fs::Metadata) -> DawResult<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        if !info.is_file() {
            return Err(crate::tr("Ожидался обычный файл записи").into());
        }
        Ok(Self {
            len: info.len(),
            modified: info.modified()?,
            #[cfg(unix)]
            identity: (info.dev(), info.ino()),
            #[cfg(unix)]
            changed: (info.ctime(), info.ctime_nsec()),
        })
    }

    fn at(path: &Path) -> DawResult<Self> {
        Self::new(path.symlink_metadata()?)
    }
}

#[derive(Default)]
pub(super) struct Sources(Vec<(PathBuf, Stamp)>);

impl Sources {
    pub fn claim(&mut self, path: &Path) -> DawResult<()> {
        let stamp = Stamp::at(path)?;
        for (used, previous) in &self.0 {
            #[cfg(unix)]
            if stamp.identity == previous.identity {
                return Err(crate::tr("Повтор файла канала в журнале записи").into());
            }
            #[cfg(not(unix))]
            let _ = previous;
            if used == path {
                return Err(crate::tr("Повтор пути канала в журнале записи").into());
            }
        }
        self.0.push((path.to_owned(), stamp));
        Ok(())
    }

    pub fn verify(&self) -> DawResult<()> {
        for (path, stamp) in &self.0 {
            if path.canonicalize()? != *path || Stamp::at(path)? != *stamp {
                return Err(crate::i18n::message(
                    "Исходник изменился во время восстановления: {}",
                    &[format_args!("{}", path.display())],
                )
                .into());
            }
        }
        Ok(())
    }
}

// Closing one fd does not release a Unix advisory lock while another
// descriptor (including a concurrent fork before exec) still refers to
// this open file description. Unlock explicitly on all exit paths.
struct JournalFile(fs::File);

#[cfg(unix)]
impl Drop for JournalFile {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(super) struct Journal {
    path: PathBuf,
    stamp: Stamp,
    bytes: Vec<u8>,
    // Keep the original open, including its advisory lock. Both automatic
    // and manual recoveries use the same lock on the original inode.
    _file: JournalFile,
}

fn read_log(file: &fs::File) -> DawResult<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(LOG_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LOG_LIMIT {
        return Err(crate::tr("Журнал больше 32 КиБ").into());
    }
    Ok(bytes)
}

impl Journal {
    pub fn open(path: &Path, mode: Mode) -> DawResult<(Self, Value)> {
        let stamp = Stamp::at(path)?;
        if stamp.len > LOG_LIMIT {
            return Err(crate::tr("Журнал больше 32 КиБ").into());
        }
        let file = fs::File::open(path)?;
        #[cfg(not(unix))]
        let _ = mode;
        #[cfg(unix)]
        {
            let lock = match mode {
                Mode::Automatic => file.try_lock(),
                Mode::Manual => file.try_lock_shared(),
            };
            lock.map_err(|e| {
                crate::i18n::message(
                    "Журнал проверяется другим процессом или недоступен для блокировки ({e})",
                    &[format_args!("{e}")],
                )
            })?;
        }
        let file = JournalFile(file);
        if Stamp::new(file.0.metadata()?)? != stamp {
            return Err(crate::tr("Журнал записи изменился при открытии").into());
        }
        let bytes = read_log(&file.0)?;
        let Entry(info) = serde_json::from_slice(&bytes)?;
        let journal = Self {
            path: path.to_owned(),
            stamp,
            bytes,
            _file: file,
        };
        journal.verify()?;
        Ok((journal, info))
    }

    pub fn verify(&self) -> DawResult<()> {
        if Stamp::at(&self.path)? != self.stamp
            || read_log(&fs::File::open(&self.path)?)? != self.bytes
        {
            return Err(crate::tr(
                "За время восстановления журнал изменился. Проверьте незавершённую запись",
            )
            .into());
        }
        Ok(())
    }

    pub fn archive(&self, folder: tempfile::TempDir) -> DawResult<()> {
        self.archive_checked(folder, |dest| self.verify_moved(dest))
    }

    pub(super) fn archive_checked(
        &self,
        mut folder: tempfile::TempDir,
        check: impl FnOnce(&Path) -> DawResult<()>,
    ) -> DawResult<()> {
        let dest = folder.path().join("capture.json");
        #[cfg(unix)]
        fs::File::open(folder.path())?.sync_all()?;
        self.verify()?;
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        renameat_with(CWD, &self.path, CWD, &dest, RenameFlags::NOREPLACE)?;
        #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
        {
            // The folder was privately created by us and starts empty.
            if dest.try_exists()? {
                return Err(crate::tr("Место для журнала уже занято").into());
            }
            fs::rename(&self.path, &dest)?;
        }

        // From here on, cleanup would erase the only copy of the log.
        folder.disable_cleanup(true);
        if let Err(e) = check(&dest) {
            // Never replace a new active log. Only enable cleanup again
            // after a successful, atomic, no-replace rollback.
            #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
            if renameat_with(CWD, &dest, CWD, &self.path, RenameFlags::NOREPLACE).is_ok() {
                folder.disable_cleanup(false);
                return Err(crate::i18n::message(
                    "Не удалось подтвердить восстановление ({e}). Журнал возвращён",
                    &[format_args!("{e}")],
                )
                .into());
            }
            return Err(crate::i18n::message(
                "Не подтверждён перенос журнала в {} ({e}). Проверьте оба пути",
                &[format_args!("{}", dest.display()), format_args!("{e}")],
            )
            .into());
        }
        Ok(())
    }

    fn verify_moved(&self, dest: &Path) -> DawResult<()> {
        let stamp = Stamp::at(dest)?;
        #[cfg(unix)]
        if stamp.identity != self.stamp.identity {
            return Err(crate::tr("Файл журнала заменён").into());
        }
        if stamp.len != self.stamp.len || read_log(&fs::File::open(dest)?)? != self.bytes {
            return Err(crate::tr("Изменились данные журнала").into());
        }
        #[cfg(unix)]
        {
            fs::File::open(dest.parent().ok_or(crate::tr("Нет папки восстановления"))?)?
                .sync_all()?;
            fs::File::open(self.path.parent().ok_or(crate::tr("Нет папки сессии"))?)?.sync_all()?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[test]
fn retry_does_not_wait_for_an_inherited_descriptor() -> DawResult<()> {
    for mode in [Mode::Automatic, Mode::Manual] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal.json");
        fs::write(&path, b"{}")?;
        let (owner, _) = Journal::open(&path, mode)?;
        let inherited = owner._file.0.try_clone()?;
        assert!(Journal::open(&path, Mode::Automatic).is_err());
        drop(owner);
        let (next, _) = Journal::open(&path, Mode::Automatic)?;
        drop(inherited);
        assert!(Journal::open(&path, Mode::Manual).is_err());
        drop(next);
        Journal::open(&path, Mode::Manual)?;
    }
    Ok(())
}
