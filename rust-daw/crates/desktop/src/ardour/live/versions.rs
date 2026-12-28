// SPDX-License-Identifier: GPL-3.0-or-later
//! SES-02. Real libardour snapshots in the private working copy.
use super::*;

pub(super) fn scan(file: &Path) -> DawResult<Arc<[String]>> {
    let mut names = vec![];
    for child in std::fs::read_dir(file.parent().ok_or(crate::tr("Нет папки сессии"))?)?
    {
        let child = child?;
        let path = child.path();
        if path.extension().is_some_and(|s| s == "ardour")
            && child.file_type()?.is_file()
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names.into())
}
impl State {
    pub fn active_version(&self) -> &str {
        self.model
            .file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    }
    pub fn check_name(&self, name: &str) -> Result<(), &'static str> {
        if !valid(name) {
            return Err(crate::tr(
                "Укажите имя до 80 символов без расширения и разделителей пути",
            ));
        }
        if self.versions.iter().any(|other| other == name) {
            return Err(crate::tr("Снимок уже существует"));
        }
        if !self.snap.session.transport.stopped
            || self.snap.session.transport.adjusting
            || self.punch.is_some()
        {
            return Err(crate::tr(
                "Сначала завершите воспроизведение, запись и правки",
            ));
        }
        Ok(())
    }
}
pub(super) fn valid(name: &str) -> bool {
    name.trim() == name
        && !name.is_empty()
        && name.len() <= 160
        && name.chars().count() <= 80
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.to_ascii_lowercase().ends_with(".ardour")
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}
impl Desk {
    pub(super) fn branch(&mut self, name: &str, activate: bool) -> DawResult<String> {
        self.state.check_name(name)?;
        if !self
            .engine
            .hello()
            .ops
            .iter()
            .any(|op| op == "session.branch")
        {
            return Err(crate::tr("Обновите движок для сохранения снимков").into());
        }
        let target = self
            .state
            .model
            .file
            .with_file_name(format!("{name}.ardour"));
        self.state.snap = self
            .engine
            .branch(&self.state.snap.version, name, activate)?;
        if activate {
            // The new snapshot, not the original file, is the target of Save,
            // capture recovery, the per-track view, and independent verification.
            let (model, rows) = readback(&target, &mut self.engine, &self.state.snap)?;
            self.state.model = model;
            self.state.regions = rows;
            self.changed = false;
        }
        self.state.versions = scan(&target)?;
        Ok(if activate {
            crate::i18n::message("Рабочий снимок · {name}", &[format_args!("{name}")])
        } else {
            crate::i18n::message(
                "Снимок сохранён · {name}   ·   Продолжаем в {}",
                &[
                    format_args!("{name}"),
                    format_args!("{}", self.state.active_version()),
                ],
            )
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_snapshots_are_siblings_and_never_implicit_filenames() {
        for name in [
            "",
            "..",
            ".secret",
            "a/b",
            "a\\b",
            "cut:1",
            "raw.ARDOUR",
            "old.",
            " b",
            "new\n",
            "a\0b",
            "a*",
        ] {
            assert!(!valid(name), "{name:?}")
        }
        assert!(valid("Микс 1.2"));
        assert!(valid(&"я".repeat(80)));
        assert!(!valid(&"я".repeat(81)));
        let temp = tempfile::tempdir().unwrap();
        for n in ["z.ardour", "a.ardour", "z.ardour.bak", "b.reclog"] {
            std::fs::write(temp.path().join(n), b"").unwrap();
        }
        assert_eq!(&*scan(&temp.path().join("a.ardour")).unwrap(), ["a", "z"]);
    }
}
