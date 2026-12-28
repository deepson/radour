// SPDX-License-Identifier: GPL-3.0-or-later
//! SES-01. libardour owns the initial graph, XML, snapshot identity, and
//! tempo map. Only committed private copies qualify for the recent list.
use super::*;
use std::{
    fs,
    process::{Command, Stdio},
    time::{Instant, UNIX_EPOCH},
};

const MARKER: &str = ".dawlab-copy-v1";
pub(crate) enum Source {
    Existing(PathBuf),
    Empty(String),
}
pub(crate) fn valid_name(name: &str) -> bool {
    versions::valid(name)
        && !name.starts_with('-')
        && !matches!(
            name.to_lowercase().as_str(),
            "interchange"
                | "history"
                | "peaks"
                | "analysis"
                | "dead"
                | "export"
                | "plugins"
                | "externals"
                | "import"
        )
}
pub(super) fn create(host: &Path, out: &Path, name: &str) -> DawResult<PathBuf> {
    if !valid_name(name) {
        return Err(crate::tr("Укажите допустимое имя новой сессии").into());
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let tmp = builder.prefix("dawlab-").tempdir_in(out.canonicalize()?)?;
    let dir = tmp.path().join(name);
    let leaf = format!("{name}.ardour");
    let file = dir.join(&leaf);
    let mut child = Command::new(host)
        .arg(&file)
        .arg("--create")
        .arg(super::view::master_for_new())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(result) = child.try_wait()? {
            if !result.success() {
                return Err(crate::tr("libardour не создал сессию").into());
            }
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(crate::tr("Создание сессии заняло больше 30 секунд").into());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let empty = Session::read_session(&file, true)?;
    if empty.rate != 48000
        || !empty.regions.is_empty()
        || empty.recovery
        || !dir.join("interchange").is_dir()
    {
        return Err(crate::tr("Не подтверждена структура новой сессии").into());
    }
    fs::write(dir.join(MARKER), leaf)?;
    let _ = tmp.keep();
    Ok(file)
}

pub(super) fn output(file: &Path) -> DawResult<&Path> {
    file.ancestors()
        .nth(3)
        .filter(|_| {
            file.ancestors()
                .nth(2)
                .and_then(|d| d.file_name())
                .and_then(|f| f.to_str())
                .is_some_and(|s| s.starts_with("dawlab-"))
        })
        .ok_or_else(|| crate::tr("Нет папки рабочих копий").into())
}
#[derive(Clone, Debug)]
pub(super) struct Recent {
    pub file: PathBuf,
    pub key: String,
    pub name: String,
    pub modified: u64,
}
impl Recent {
    fn candidate(parent: fs::DirEntry) -> Option<Self> {
        let key = parent.file_name().to_str()?.to_owned();
        if key.len() != 13
            || !key
                .strip_prefix("dawlab-")?
                .bytes()
                .all(|c| c.is_ascii_alphanumeric())
            || !parent.file_type().ok()?.is_dir()
        {
            return None;
        }
        let mut children = fs::read_dir(parent.path()).ok()?;
        let child = children.next()?.ok()?;
        if children.next().is_some() || !child.file_type().ok()?.is_dir() {
            return None;
        }
        let dir = child.path();
        if dir.join(recovery::JOURNAL).exists() {
            return None;
        }
        #[cfg(target_os = "linux")]
        let _lock = {
            let folder = fs::File::open(&dir).ok()?;
            folder.try_lock_shared().ok()?;
            folder
        };
        let mark = dir.join(MARKER);
        let meta = mark.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 255 {
            return None;
        }
        let leaf = fs::read_to_string(mark).ok()?;
        let name = leaf.strip_suffix(".ardour")?;
        if !versions::valid(name) {
            return None;
        }
        let file = dir.join(&leaf);
        let meta = file.symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let modified = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs();
        Some(Self {
            file,
            key,
            name: name.into(),
            modified,
        })
    }
    pub fn status(&self) -> Value {
        json!({"id":self.key,"name":self.name,"modified":self.modified})
    }
}
pub(super) fn recent(out: &Path) -> DawResult<Vec<Recent>> {
    let mut list = fs::read_dir(out)?
        .filter_map(Result::ok)
        .filter_map(Recent::candidate)
        .collect::<Vec<_>>();
    list.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then(a.key.cmp(&b.key)));
    list.truncate(128);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_recent_only() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "",
            "..",
            " /tmp",
            "Test.ardour",
            "a/b",
            "a\\b",
            "--new",
            ".hidden",
            "Import",
            "x\ny",
        ] {
            assert!(!valid_name(name))
        }
        assert!(valid_name("Музыка 02"));
        for (i, key) in [
            "dawlab-a12345",
            "dawlab-a23456",
            "dawlab-a34567",
            "ordinary",
        ]
        .iter()
        .enumerate()
        {
            let d = root.path().join(key).join("Session");
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("Session.ardour"), "").unwrap();
            fs::write(
                d.join(MARKER),
                if i == 1 {
                    "../Session.ardour"
                } else {
                    "Session.ardour"
                },
            )
            .unwrap();
            if i == 2 {
                fs::write(d.join(recovery::JOURNAL), "").unwrap()
            }
        }
        let list = recent(root.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, "dawlab-a12345");
        assert_eq!(output(&list[0].file).unwrap(), root.path());
    }
}
