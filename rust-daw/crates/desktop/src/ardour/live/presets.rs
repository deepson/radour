// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-02, INST-05. Port presets for the admitted plugin bank.
//! The engine owner serializes library edits. It never writes to the
//! original session, $HOME/.lv2, or any of the installed plugin bundles.
use super::*;
use engine::Slot;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
};
type Values = BTreeMap<u32, f64>;
type Entries = BTreeMap<String, Values>;
type Library = BTreeMap<String, Arc<Entries>>;
const DEFAULT: &str = "По умолчанию";
const LIMIT: usize = 4 * 1024 * 1024;
const HISTORY: usize = 16;

fn checked_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= 64
        && !name.chars().any(char::is_control)
}
fn read(path: &Path) -> DawResult<Library> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Library::new()),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(crate::tr("Недоступная библиотека пресетов").into());
    }
    let decoded: BTreeMap<String, Entries> = serde_json::from_slice(&fs::read(path)?)?;
    if decoded.len() > 512
        || decoded.iter().any(|(uri, rows)| {
            uri.is_empty()
                || uri.len() > 256
                || rows.len() > 128
                || rows.iter().any(|(name, v)| {
                    !checked_name(name)
                        || name == DEFAULT
                        || v.is_empty()
                        || v.len() > 512
                        || v.iter().any(|(&port, x)| port >= 512 || !x.is_finite())
                })
        })
    {
        return Err(crate::tr("Повреждена библиотека пресетов").into());
    }
    Ok(decoded.into_iter().map(|(k, v)| (k, Arc::new(v))).collect())
}
// Another thread may fork a helper just before this scope ends. On Unix
// close then leaves the lock held until the child executes its new image.
// Unlock the open file description explicitly, including on early returns.
struct LibraryLock(fs::File);
impl LibraryLock {
    fn acquire(path: &Path) -> DawResult<Self> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        file.try_lock()
            .map_err(|_| crate::tr("Библиотека пресетов занята"))?;
        Ok(Self(file))
    }
}
impl Drop for LibraryLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn commit(path: &Path, expected: &Library, next: &Library) -> DawResult<()> {
    let parent = path.parent().ok_or(crate::tr("Нет каталога пресетов"))?;
    fs::create_dir_all(parent)?;
    let _guard = LibraryLock::acquire(path)?;
    if read(path)? != *expected {
        return Err(crate::tr("Пресеты изменились в другом окне. Откройте сессию заново").into());
    }
    let flat: BTreeMap<_, _> = next.iter().map(|(k, v)| (k, v.as_ref())).collect();
    let data = serde_json::to_vec(&flat)?;
    if data.len() > LIMIT || next.len() > 512 {
        return Err(crate::tr("Слишком много пресетов").into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&data)?;
    temp.as_file_mut().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

// The port numbers and values correspond to Ardour's GPL ACE definitions.
// See the per-symbol checks against the original .ttl.in files below.
// Output meters and host bypass are never programmable. Delay presets leave
// feedback and the dotted subdivision untouched, as in the upstream bundle.
fn factory(uri: &str) -> Vec<(&'static str, Values)> {
    match uri {
        "urn:ardour:a-comp" | "urn:ardour:a-comp#stereo" => {
            let ports = [0, 1, 2, 3, 4, 5, 9];
            [
                ("PoppySnare", [10., 10., 1., 5., -18., 6., 0.]),
                ("VocalLeveller", [50., 400., 8., 5., -16., 9., 0.]),
                ("Zero", [10., 80., 0., 4., 0., 0., 0.]),
            ]
            .into_iter()
            .map(|(name, row)| (name, ports.into_iter().zip(row).collect()))
            .collect()
        }
        "urn:ardour:a-delay" => vec![(
            "Zero",
            Values::from([
                (3, 0.),
                (4, 0.),
                (5, 160.),
                (6, 3.),
                (7, 50.),
                (9, 6000.),
                (10, 0.),
            ]),
        )],
        _ => vec![],
    }
}

#[derive(Default, Clone)]
pub(super) struct Bank {
    path: Option<PathBuf>,
    users: Library,
    // Histories are by URI so editing a compressor cannot undo an EQ save.
    past: BTreeMap<String, Vec<Arc<Entries>>>,
    future: BTreeMap<String, Vec<Arc<Entries>>>,
}
pub(super) struct Entry<'a> {
    pub name: &'a str,
    pub user: bool,
    pub active: bool,
    ports: usize,
}
impl Bank {
    pub fn load() -> Self {
        let path =
            crate::ui::layout::config_path().map(|p| p.with_file_name("lv2-presets-v1.json"));
        if let Some(path) = path
            && let Ok(users) = read(&path)
        {
            Self {
                path: Some(path),
                users,
                ..Self::default()
            }
        } else {
            Self::default()
        }
    }
    pub fn available(&self) -> bool {
        self.path.is_some()
    }
    pub fn history(&self, uri: &str, redo: bool) -> bool {
        (if redo { &self.future } else { &self.past })
            .get(uri)
            .is_some_and(|h| !h.is_empty())
    }
    pub fn matches(&self, fx: &Slot, name: &str) -> bool {
        if name == DEFAULT {
            return fx
                .controls
                .iter()
                .all(|p| p.value as f32 == p.normal as f32);
        }
        if let Some(values) = self.users.get(&fx.uri).and_then(|u| u.get(name)) {
            return values.len() == fx.controls.len()
                && fx.controls.iter().all(|p| {
                    values
                        .get(&p.index)
                        .is_some_and(|x| *x as f32 == p.value as f32)
                });
        }
        factory(&fx.uri).iter().any(|(n, row)| {
            *n == name
                && row.iter().all(|(port, x)| {
                    fx.controls
                        .iter()
                        .any(|p| p.index == *port && p.value as f32 == *x as f32)
                })
        })
    }
    pub fn entries(&self, fx: &Slot) -> Vec<Entry<'_>> {
        let mut entries = vec![Entry {
            name: DEFAULT,
            user: false,
            active: self.matches(fx, DEFAULT),
            ports: fx.controls.len(),
        }];
        for (name, row) in factory(&fx.uri) {
            entries.push(Entry {
                name,
                user: false,
                active: self.matches(fx, name),
                ports: row.len(),
            });
        }
        if let Some(users) = self.users.get(&fx.uri) {
            for (name, row) in users.iter() {
                entries.push(Entry {
                    name,
                    user: true,
                    active: self.matches(fx, name),
                    ports: row.len(),
                })
            }
        }
        entries
    }
    fn describe(&self, fx: &Slot) -> Value {
        let list=self.entries(fx).into_iter().map(|row| json!({"name":row.name,"user":row.user,"active":row.active,"ports":row.ports})).collect::<Vec<_>>();
        json!({"uri":fx.uri,"entries":list,"writable":self.available(),"undo":self.history(&fx.uri,false),"redo":self.history(&fx.uri,true)})
    }
    fn apply(&self, route: &str, fx: &Slot, name: &str) -> DawResult<Value> {
        let row = if name == DEFAULT {
            fx.controls
                .iter()
                .map(|p| (p.index, p.normal))
                .collect::<Values>()
        } else if let Some((_, row)) = factory(&fx.uri).into_iter().find(|(n, _)| *n == name) {
            row
        } else {
            let values = self
                .users
                .get(&fx.uri)
                .and_then(|u| u.get(name))
                .ok_or(crate::tr("Нет такого пресета"))?;
            if values.len() != fx.controls.len() {
                return Err(crate::tr("Изменился набор портов плагина").into());
            }
            values.clone()
        };
        let mut indices = Vec::new();
        let mut values = Vec::new();
        for (i, x) in row {
            let p = fx
                .controls
                .iter()
                .find(|p| p.index == i)
                .ok_or(crate::tr("Порт отсутствует"))?;
            if !x.is_finite() || x < p.min || x > p.max {
                return Err(crate::tr("Значение вне диапазона").into());
            }
            if p.value as f32 == x as f32 {
                continue;
            }
            if !p.writable {
                return Err(crate::i18n::message(
                    "Параметр защищён · {}",
                    &[format_args!("{}", p.label)],
                )
                .into());
            }
            indices.push(i);
            values.push(x);
        }
        Ok(
            json!({"op":"console.values","route":route,"slot":fx.id,"indices":indices,"values":values}),
        )
    }
    fn modify(&mut self, fx: &Slot, op: &str, name: &str, new_name: &str) -> DawResult<()> {
        let path = self.path.as_ref().ok_or(crate::tr(
            "Библиотека недоступна. Файл сохранён без изменений",
        ))?;
        let key = &fx.uri;
        let old = self.users.get(key).cloned().unwrap_or_default();
        let mut rows = old.as_ref().clone();
        let insert = match op {
            "save" => name,
            "rename" => new_name,
            _ => "",
        };
        if matches!(op, "save" | "rename")
            && (!checked_name(insert)
                || self
                    .entries(fx)
                    .iter()
                    .any(|e| e.name.to_lowercase() == insert.to_lowercase()))
        {
            return Err(crate::tr("Пустое, недопустимое или занятое имя").into());
        }
        if !matches!(op, "undo" | "redo" | "save") && !rows.contains_key(name) {
            return Err(crate::tr("Выберите пользовательский пресет").into());
        }
        let next = match op {
            "save" | "update" => {
                let data = fx
                    .controls
                    .iter()
                    .map(|p| (p.index, p.value))
                    .collect::<Values>();
                if data.is_empty()
                    || data.len() > 512
                    || data.iter().any(|(&i, v)| i >= 512 || !v.is_finite())
                {
                    return Err(crate::tr("Нет сохраняемых управляющих портов").into());
                }
                rows.insert(name.to_owned(), data);
                if rows.len() > 128 {
                    return Err(crate::tr("Для плагина уже сохранено 128 пресетов").into());
                }
                Arc::new(rows)
            }
            "rename" => {
                let data = rows.remove(name).ok_or(crate::tr("Нет пресета"))?;
                rows.insert(new_name.to_owned(), data);
                Arc::new(rows)
            }
            "delete" => {
                rows.remove(name);
                Arc::new(rows)
            }
            "undo" | "redo" => (if op == "undo" {
                &self.past
            } else {
                &self.future
            })
            .get(key)
            .and_then(|h| h.last())
            .cloned()
            .ok_or(crate::tr("Нет действия в истории пресетов"))?,
            _ => return Err(crate::tr("Нет такой операции").into()),
        };
        if old == next {
            return Ok(());
        }
        let mut library = self.users.clone();
        if next.is_empty() {
            library.remove(key);
        } else {
            library.insert(key.clone(), next);
        }
        commit(path, &self.users, &library)?;
        let past = self.past.entry(key.clone()).or_default();
        let future = self.future.entry(key.clone()).or_default();
        if op == "undo" {
            past.pop();
            future.push(old);
        } else {
            if op == "redo" {
                future.pop();
            } else {
                future.clear();
            }
            past.push(old);
            if past.len() > HISTORY {
                past.remove(0);
            }
        }
        self.users = library;
        Ok(())
    }
}
impl Desk {
    fn slot_for_preset(&self, a: &Value) -> DawResult<&Slot> {
        let fx = self
            .state
            .music
            .console
            .iter()
            .find(|r| a["route"] == r.id)
            .and_then(|r| {
                r.slots.iter().find(|fx| {
                    a["slot"] == fx.id
                        && fx.kind == "fx"
                        && !fx.uri.is_empty()
                        && !fx.controls.is_empty()
                })
            })
            .ok_or(crate::tr("Не найдена вставка эффекта"))?;
        Ok(fx)
    }
    pub(super) fn preset_list(&self, a: &Value) -> DawResult<Value> {
        Ok(self.state.presets.describe(self.slot_for_preset(a)?))
    }
    pub(super) fn preset_command(&mut self, a: &Value) -> DawResult<String> {
        let t = &self.state.snap.session.transport;
        if t.adjusting || t.exporting() || t.recording {
            return Err(crate::tr("Сначала завершите текущую операцию").into());
        }
        let op = a["action"].as_str().ok_or("action")?;
        let name = a["name"].as_str().ok_or("name")?;
        let target = a["new_name"].as_str().ok_or("new_name")?;
        let fx = self.slot_for_preset(a)?;
        if op == "apply" {
            let edit = self
                .state
                .presets
                .apply(a["route"].as_str().ok_or("route")?, fx, name)?;
            if edit["indices"].as_array().is_some_and(|a| !a.is_empty()) {
                self.execute(Action::Console(edit))?;
            }
            Ok(crate::i18n::message(
                "Применён пресет · {name}",
                &[format_args!("{name}")],
            ))
        } else {
            let fx = fx.clone();
            Arc::make_mut(&mut self.state.presets).modify(&fx, op, name, target)?;
            Ok(crate::tr("Библиотека пресетов обновлена").into())
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn slot() -> Slot {
        serde_json::from_value(json!({"name":"ACE Compressor","uri":"urn:ardour:a-comp","kind":"fx","id":"4","enabled":true,"inputs":1,"outputs":1,
        "controls":[{"index":4,"label":"Threshold","value":-15.,"writable":true,"unit":0.5,"min":-60.,"max":0.,"normal":0.,"toggle":false,"integer":false,"display":"-15 dB"}]})).unwrap()
    }
    #[cfg(unix)]
    #[test]
    fn duplicated_descriptor_cannot_extend_the_library_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.json");
        let guard = LibraryLock::acquire(&path).unwrap();
        let inherited = guard.0.try_clone().unwrap();
        assert!(LibraryLock::acquire(&path).is_err());
        drop(guard);
        let next = LibraryLock::acquire(&path).unwrap();
        drop(inherited);
        assert!(LibraryLock::acquire(&path).is_err());
        drop(next);
        LibraryLock::acquire(&path).unwrap();
    }
    #[test]
    fn library_is_atomic_bounded_and_separate_from_parameter_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.json");
        let mut b = Bank {
            path: Some(path.clone()),
            ..Bank::default()
        };
        let mut fx = slot();
        let mut stale = b.clone();
        b.modify(&fx, "save", "Тихо", "").unwrap();
        assert_eq!(read(&path).unwrap(), b.users);
        assert!(stale.modify(&fx, "save", "Другой", "").is_err());
        assert!(b.modify(&fx, "save", "PoppySnare", "").is_err());
        assert!(b.modify(&fx, "rename", "Тихо", "\n").is_err());
        assert!(b.modify(&fx, "delete", "Zero", "").is_err());
        b.modify(&fx, "rename", "Тихо", "Голос").unwrap();
        fx.controls[0].value = -9.;
        let op = b.apply("2", &fx, "Голос").unwrap();
        assert_eq!(op["indices"], json!([4]));
        assert_eq!(op["values"], json!([-15.]));
        fx.controls[0].writable = false;
        assert!(b.apply("2", &fx, "Голос").is_err());
        b.modify(&fx, "delete", "Голос", "").unwrap();
        assert!(b.users.is_empty());
        b.modify(&fx, "undo", "", "").unwrap();
        assert_eq!(b.users[&fx.uri]["Голос"][&4], -15.);
        b.modify(&fx, "redo", "", "").unwrap();
        assert!(read(&path).unwrap().is_empty());
        fs::write(&path, "{").unwrap();
        assert!(b.modify(&fx, "undo", "", "").is_err());
        assert!(b.users.is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"{");
    }
    #[test]
    fn factory_ports_match_the_actual_ardour_bundles() {
        let comp = include_str!("../../../../../../libs/plugins/a-comp.lv2/presets.ttl.in");
        let delay = include_str!("../../../../../../libs/plugins/a-delay.lv2/presets.ttl.in");
        let c = include_str!("../../../../../../libs/plugins/a-comp.lv2/a-comp.ttl.in");
        let cs = include_str!("../../../../../../libs/plugins/a-comp.lv2/a-comp#stereo.ttl.in");
        let d = include_str!("../../../../../../libs/plugins/a-delay.lv2/a-delay.ttl.in");
        let cm = include_str!("../../../../../../libs/plugins/a-comp.lv2/manifest.ttl.in");
        let dm = include_str!("../../../../../../libs/plugins/a-delay.lv2/manifest.ttl.in");
        for (uri, ports, presets, manifest) in [
            ("urn:ardour:a-comp", c, comp, cm),
            ("urn:ardour:a-comp#stereo", cs, comp, cm),
            ("urn:ardour:a-delay", d, delay, dm),
        ] {
            let definitions = factory(uri);
            for (name, row) in definitions {
                let target = manifest.split('<').collect::<Vec<_>>(); // "appliesTo" references the plugin URI
                assert!(target.iter().any(|entry| entry.starts_with(uri)
                    && entry.contains(&format!("rdfs:label \"{name}\""))));
                let key = manifest
                    .split(&format!("rdfs:label \"{name}\""))
                    .next()
                    .unwrap()
                    .rsplit("\n<")
                    .next()
                    .unwrap()
                    .split('>')
                    .next()
                    .unwrap();
                let body = presets
                    .split(&format!("<{key}>"))
                    .nth(1)
                    .unwrap()
                    .split("] .")
                    .next()
                    .unwrap();
                for (port, value) in row {
                    let symbol = ports
                        .split(&format!("lv2:index {port} ;"))
                        .nth(1)
                        .unwrap()
                        .split("lv2:symbol \"")
                        .nth(1)
                        .unwrap()
                        .split('"')
                        .next()
                        .unwrap();
                    let literal = body
                        .split(&format!("lv2:symbol \"{symbol}\""))
                        .nth(1)
                        .unwrap()
                        .split("pset:value ")
                        .nth(1)
                        .unwrap()
                        .split_whitespace()
                        .next()
                        .unwrap()
                        .parse::<f64>()
                        .unwrap();
                    assert_eq!(literal, value, "{uri} {name} {symbol}");
                }
            }
        }
    }
}
