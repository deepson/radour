// SPDX-License-Identifier: GPL-3.0-or-later
//! Named local JACK groups. Names and order never grant permission to patch.
use super::*;
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MAX_FILE: usize = 256 * 1024;
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Group {
    name: String,
    input: bool,
    midi: bool,
    ports: Vec<String>,
}
impl Group {
    fn valid(&self) -> bool {
        let unique: BTreeSet<_> = self.ports.iter().collect();
        !self.name.is_empty()
            && self.name.len() <= 96
            && self.name == self.name.trim()
            && !self.name.chars().any(char::is_control)
            && (1..=32).contains(&self.ports.len())
            && unique.len() == self.ports.len()
            && self
                .ports
                .iter()
                .all(|p| p.len() <= 1024 && p.contains(':') && !p.chars().any(char::is_control))
    }
    fn fits(&self, other: &Self) -> bool {
        self.input == other.input && self.midi == other.midi
    }
    fn same_name(&self, other: &Self) -> bool {
        self.fits(other) && self.name.to_lowercase() == other.name.to_lowercase()
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Groups {
    items: Vec<Group>,
}

// A helper started by another thread can inherit the open file description
// until exec. Release the lock at the end of the edit, even on a stale read.
struct GroupLock(std::fs::File);
impl GroupLock {
    fn acquire(parent: &Path) -> io::Result<Self> {
        let guard = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(parent.join("port-groups-v1.lock"))?;
        guard
            .try_lock()
            .map_err(|_| io::Error::other(crate::tr("Группы открыты в другом окне")))?;
        Ok(Self(guard))
    }
}
impl Drop for GroupLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Groups {
    fn path() -> io::Result<PathBuf> {
        crate::ui::layout::config_path()
            .map(|p| p.with_file_name("port-groups-v1.json"))
            .ok_or_else(|| io::Error::other(crate::tr("Нет каталога настроек")))
    }
    fn read(path: &Path) -> io::Result<Self> {
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || m.len() > MAX_FILE as u64 => {
                return Err(io::Error::other(crate::tr("Проверьте файл групп портов")));
            }
            _ => {}
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut data)?;
        if data.len() > MAX_FILE {
            return Err(io::Error::other(crate::tr(
                "Группы занимают больше 256 КиБ",
            )));
        }
        let groups: Self = serde_json::from_slice(&data)?;
        let mut keys = BTreeSet::new();
        if groups.items.len() > 64
            || !groups
                .items
                .iter()
                .all(|g| g.valid() && keys.insert((g.name.to_lowercase(), g.input, g.midi)))
        {
            return Err(io::Error::other(crate::tr("Некорректная группа портов")));
        }
        Ok(groups)
    }
    fn edit(&mut self, path: &Path, group: &Group, replace: bool, delete: bool) -> io::Result<()> {
        if !group.valid() {
            return Err(io::Error::other(crate::tr(
                "Задайте имя и выберите от 1 до 32 различных портов",
            )));
        }
        let mut next = self.clone();
        let found = next.items.iter().position(|g| g.same_name(group));
        match (found, delete, replace) {
            (Some(i), true, _) => {
                next.items.remove(i);
            }
            (Some(i), false, true) => next.items[i] = group.clone(),
            (Some(_), false, false) => {
                return Err(io::Error::other(crate::tr(
                    "Имя занято. Для замены удерживайте Shift",
                )));
            }
            (None, true, _) => {
                return Err(io::Error::other(crate::tr("Выберите сохранённую группу")));
            }
            (None, false, _) if next.items.len() < 64 => next.items.push(group.clone()),
            (None, false, _) => return Err(io::Error::other(crate::tr("Уже сохранено 64 группы"))),
        }
        let data = serde_json::to_vec_pretty(&next)?;
        if data.len() > MAX_FILE {
            return Err(io::Error::other(crate::tr(
                "Группы занимают больше 256 КиБ",
            )));
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other(crate::tr("Нет каталога настроек")))?;
        std::fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&data)?;
        tmp.as_file().sync_all()?;
        // Never overwrite another editor's changes with a stale list.
        let _lock = GroupLock::acquire(parent)?;
        if *self != Self::read(path)? {
            return Err(io::Error::other(crate::tr(
                "Группы изменены в другой сессии. Откройте список заново",
            )));
        }
        tmp.persist(path)?;
        *self = next;
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Panel {
    route: String,
    first: u32,
    library: Groups,
    draft: Group,
    select_name: bool,
    message: String,
}
impl Live {
    pub(in super::super) fn open_bundles(
        &mut self,
        route: String,
        side: patchbay::Side,
        first: u32,
    ) {
        let library = match Groups::path().and_then(|path| Groups::read(&path)) {
            Ok(data) => data,
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        };
        let draft = Group {
            name: String::new(),
            input: side.input,
            midi: side.midi,
            ports: Vec::new(),
        };
        let panel = Panel {
            route,
            first,
            library,
            draft,
            select_name: true,
            message: String::new(),
        };
        self.float_at(
            Popup::Bundles(Box::new(panel)),
            point(px(0.), px(0.)),
            String::new(),
        );
        self.send(Action::Ports);
    }
    fn bundle_panel(&mut self) -> Option<&mut Panel> {
        if let Popup::Bundles(p) = &mut self.floating.as_mut()?.menu {
            Some(p)
        } else {
            None
        }
    }
}
impl Panel {
    fn side(&self) -> patchbay::Side {
        patchbay::Side {
            input: self.draft.input,
            midi: self.draft.midi,
        }
    }
    fn edit(&mut self, replace: bool, delete: bool) {
        if delete && !replace {
            self.message = crate::tr("Для удаления сохранённой группы удерживайте Shift").into();
            return;
        }
        let mut group = self.draft.clone();
        group.name = group.name.trim().to_owned();
        self.message = match Groups::path()
            .and_then(|path| self.library.edit(&path, &group, replace, delete))
        {
            Ok(()) if delete => crate::tr("Группа удалена. Текущие соединения сохранены").into(),
            Ok(()) => {
                self.draft = group;
                self.select_name = true;
                crate::tr("Сохранено в профиле. Устройства не подключались").into()
            }
            Err(e) => e.to_string(),
        }
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if matches!(key, "enter" | "return") {
            self.edit(k.modifiers.shift, false);
            return;
        }
        if ctrl && matches!(key, "a" | "ф") {
            self.select_name = true;
            return;
        }
        if matches!(key, "backspace" | "delete") {
            if self.select_name {
                self.draft.name.clear()
            } else {
                self.draft.name.pop();
            }
            self.select_name = false;
            return;
        }
        let text = if ctrl && matches!(key, "v" | "м") {
            cx.read_from_clipboard().and_then(|it| it.text())
        } else if ctrl || k.modifiers.alt {
            None
        } else if key == "space" {
            Some(" ".into())
        } else {
            k.key_char
                .clone()
                .or_else(|| (key.chars().count() == 1).then(|| key.into()))
        };
        if let Some(text) = text
            && !text.is_empty()
            && !text.chars().any(char::is_control)
        {
            let n = if self.select_name {
                0
            } else {
                self.draft.name.len()
            };
            if n + text.len() <= 96 {
                self.draft.name.truncate(n);
                self.draft.name.push_str(&text);
                self.select_name = false;
                self.message.clear();
            }
        }
    }
    fn wires<'a>(&self, r: &'a Strip) -> &'a [(u32, String)] {
        match (self.draft.midi, self.draft.input) {
            (true, true) => &r.midi_external_in,
            (true, false) => &r.midi_external_out,
            (false, true) => &r.external_in,
            (false, false) => &r.external_out,
        }
    }
    fn live(&self, r: &Strip, i: usize) -> bool {
        self.wires(r)
            .iter()
            .any(|(n, name)| *n == self.first + i as u32 && self.draft.ports.get(i) == Some(name))
    }
    fn change(&mut self, i: usize, step: isize) {
        let ports = &mut self.draft.ports;
        if i >= ports.len() {
            return;
        }
        if step == 0 {
            ports.remove(i);
        } else if let Some(j) = i.checked_add_signed(step)
            && j < ports.len()
        {
            ports.swap(i, j);
        }
        self.message.clear();
    }
    fn choices(&self, cx: &Context<Live>) -> Div {
        let mut list = stack().id("port-library").overflow_y_scroll();
        for (i, g) in self
            .library
            .items
            .iter()
            .enumerate()
            .filter(|(_, g)| g.fits(&self.draft))
        {
            list = list.child(
                tool(
                    cx,
                    ("port-group", i),
                    format!("{} · {}", g.name, g.ports.len()),
                    g == &self.draft,
                    move |v, _, _| {
                        if let Some(p) = v.bundle_panel()
                            && let Some(g) = p.library.items.get(i)
                        {
                            p.draft = g.clone();
                            p.select_name = true;
                            p.message.clear();
                        }
                    },
                )
                .w_full()
                .truncate(),
            );
        }
        stack()
            .w(px(177.))
            .flex_none()
            .child(
                label(crate::tr("Сохранённые группы"), GOLD)
                    .h(px(23.))
                    .flex_none(),
            )
            .child(list)
    }
    fn selected(&self, cx: &Context<Live>, r: &Strip, available: &BTreeSet<&String>) -> Div {
        let mut list = stack().id("group-order").overflow_y_scroll();
        for (i, name) in self.draft.ports.iter().enumerate() {
            let ch = self.first + i as u32;
            let (mark, color) = if !available.contains(name) {
                (crate::tr("нет"), GOLD)
            } else if ch >= self.side().count(r) {
                ("×", GOLD)
            } else if self.live(r, i) {
                ("✓", GREEN)
            } else {
                ("", INK)
            };
            let full = name.clone();
            let mut row = pack().pl_1().h(px(24.)).flex_none().child(
                label(format!("{} {mark} {name}", ch + 1), color)
                    .id(("bundle-caption", i))
                    .tooltip(move |_, app| app.new(|_| icons::Hint(full.clone().into())).into())
                    .text_size(px(11.))
                    .flex_1()
                    .truncate(),
            );
            for (step, cap) in [(-1, "↑"), (1, "↓"), (0, "×")] {
                row = row.child(
                    tool(
                        cx,
                        ("move-port", 3 * i + (step + 1) as usize),
                        cap,
                        false,
                        move |v, _, _| {
                            if let Some(p) = v.bundle_panel() {
                                p.change(i, step)
                            }
                        },
                    )
                    .w(px(21.)),
                );
            }
            list = list.child(row);
        }
        stack()
            .w(px(289.))
            .flex_none()
            .child(
                label(crate::tr("Канал полосы и порядок"), GOLD)
                    .h(px(23.))
                    .flex_none(),
            )
            .child(list)
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>) -> Div {
        let Some(s) = v.state.as_ref() else {
            return div();
        };
        let Some(r) = s.music.console.iter().find(|r| r.id == self.route) else {
            return div();
        };
        let side = self.side();
        let first = self.first;
        let width = (v.dimensions.0 - 20.).clamp(680., 800.);
        let height = (v.dimensions.1 - 20.).clamp(280., 426.);
        let banks = [
            connections::external_ports(s, side.input, side.midi, false),
            connections::external_ports(s, side.input, side.midi, true),
        ];
        let all: Vec<_> = banks
            .iter()
            .flat_map(|ports| ports.iter())
            .filter(|p| p.contains(':'))
            .collect();
        let available = all.iter().copied().collect::<BTreeSet<_>>();
        let mut ports = stack().id("ports-available").overflow_y_scroll();
        for (i, &name) in all.iter().enumerate() {
            let port = name.clone();
            let full = port.clone();
            ports = ports.child(
                tool(
                    cx,
                    ("select-device", i),
                    name.clone(),
                    self.draft.ports.contains(name),
                    move |v, _, _| {
                        if let Some(p) = v.bundle_panel() {
                            if let Some(k) = p.draft.ports.iter().position(|n| n == &port) {
                                p.change(k, 0)
                            } else if p.draft.ports.len() < 32 {
                                p.draft.ports.push(port.clone());
                                p.message.clear()
                            } else {
                                p.message = crate::tr("Максимум 32 канала в одной группе").into();
                            }
                        }
                    },
                )
                .tooltip(move |_, app| app.new(|_| icons::Hint(full.clone().into())).into())
                .h(px(24.))
                .w_full()
                .truncate()
                .text_size(px(11.)),
            );
        }
        let displayed = stack()
            .flex_1()
            .child(label(crate::tr("Порты JACK"), GOLD).h(px(23.)).flex_none())
            .child(ports);
        let at = if side.input {
            crate::tr("Входы")
        } else {
            crate::tr("Выходы")
        };
        let title = crate::i18n::message(
            "{} · {at} {} · с канала {} из {}",
            &[
                format_args!("{}", r.name),
                format_args!("{at}"),
                format_args!("{}", side.label()),
                format_args!("{}", first + 1),
                format_args!("{}", side.count(r)),
            ],
        );
        let full =
            !self.draft.ports.is_empty() && (0..self.draft.ports.len()).all(|i| self.live(r, i));
        let action = json!({"op":"device.bundle","type":if side.midi{"midi"}else{"audio"},"input":side.input,
            "channel":first,"route":r.id,"ports":self.draft.ports,"enabled":!full});
        let entry = if self.draft.name.is_empty() {
            crate::tr("Введите имя группы").to_owned()
        } else {
            self.draft.name.clone()
        };
        let ready = !self.draft.ports.is_empty()
            && self.draft.ports.iter().all(|p| available.contains(p))
            && first as usize + self.draft.ports.len() <= side.count(r) as usize;
        let message = if !self.message.is_empty() {
            self.message.as_str()
        } else if !ready && !self.draft.ports.is_empty() {
            crate::tr("Проверьте отсутствующие порты и число каналов")
        } else {
            crate::tr("Выберите порты по порядку. Shift при сохранении заменит одноимённую группу.")
        };
        stack()
            .absolute()
            .left(px((v.dimensions.0 - width) * 0.5))
            .top(px((v.dimensions.1 - height) * 0.5))
            .w(px(width))
            .h(px(height))
            .bg(dialog_style::raised(BAR))
            .shadow_lg()
            .occlude()
            .p_2()
            .child(
                pack()
                    .flex_none()
                    .h(px(29.))
                    .child(label(title, INK).flex_1().truncate())
                    .child(tool(
                        cx,
                        "bundle-refresh",
                        crate::tr("Обновить F5"),
                        false,
                        |v, _, _| v.send(Action::Ports),
                    ))
                    .child(tool(cx, "bundle-close", "×", false, |v, _, _| {
                        v.floating = None
                    })),
            )
            .child(
                pack()
                    .flex_none()
                    .h(px(30.))
                    .child(
                        label(entry, if self.select_name { GOLD } else { INK })
                            .flex_1()
                            .bg(rgb(BLACK))
                            .px_1()
                            .truncate(),
                    )
                    .child(tool(
                        cx,
                        "bundle-new",
                        crate::tr("Новая"),
                        false,
                        |v, _, _| {
                            if let Some(p) = v.bundle_panel() {
                                p.draft.name.clear();
                                p.draft.ports.clear();
                                p.message.clear();
                                p.select_name = true;
                            }
                        },
                    ))
                    .child(tool(
                        cx,
                        "bundle-save",
                        crate::tr("Сохранить"),
                        false,
                        |v, w, _| {
                            if let Some(p) = v.bundle_panel() {
                                p.edit(w.modifiers().shift, false)
                            }
                        },
                    ))
                    .child(tool(
                        cx,
                        "bundle-delete",
                        crate::tr("Shift · удалить"),
                        false,
                        |v, w, _| {
                            if let Some(p) = v.bundle_panel() {
                                p.edit(w.modifiers().shift, true)
                            }
                        },
                    )),
            )
            .child(
                pack()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.choices(cx).h_full())
                    .child(displayed.h_full())
                    .child(self.selected(cx, r, &available).h_full()),
            )
            .child(
                pack()
                    .h(px(30.))
                    .flex_none()
                    .child(label(message, MUTED).flex_1().truncate().text_size(px(11.)))
                    .child(
                        tool(
                            cx,
                            "bundle-connect",
                            if full {
                                crate::tr("Отключить группу")
                            } else {
                                crate::tr("Подключить группу")
                            },
                            full,
                            move |v, _, _| {
                                if !v.waiting && ready {
                                    if let Some(p) = v.bundle_panel() {
                                        p.message.clear();
                                    }
                                    v.send(Action::Console(action.clone()));
                                }
                            },
                        )
                        .w(px(155.))
                        .when(!ready, |el| el.opacity(0.55)),
                    ),
            )
            .child(
                label(v.status.clone(), MUTED)
                    .h(px(19.))
                    .flex_none()
                    .truncate()
                    .text_size(px(11.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, GroupLock, Groups, MAX_FILE};
    fn set(input: bool) -> Group {
        let side = if input { "capture" } else { "playback" };
        Group {
            name: "Студия".into(),
            input,
            midi: false,
            ports: (1..=if input { 8 } else { 2 })
                .map(|n| format!("Rack:{side}_{n}"))
                .collect(),
        }
    }

    #[test]
    fn recall_custom_order_distinguish_sides_and_reject_stale_writes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("groups.json");
        let mut a = Groups::read(&path).unwrap();
        let mut stale = a.clone();
        let mut input = set(true);
        a.edit(&path, &input, false, false).unwrap();
        let output = set(false);
        assert!(stale.edit(&path, &output, false, false).is_err());
        assert_eq!(Groups::read(&path).unwrap(), a);
        a.edit(&path, &output, false, false).unwrap();
        input.ports.rotate_right(3);
        assert!(a.edit(&path, &input, false, false).is_err());
        a.edit(&path, &input, true, false).unwrap();
        assert_eq!(
            Groups::read(&path).unwrap().items,
            vec![input.clone(), output.clone()]
        );
        a.edit(&path, &input, true, true).unwrap();
        assert_eq!(Groups::read(&path).unwrap().items, vec![output]);
    }

    #[test]
    fn locked_storage_never_overwrites_or_empties_the_draft() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("groups.json");
        let mut a = Groups::default();
        a.edit(&path, &set(false), false, false).unwrap();
        let before = a.clone();
        let guard = GroupLock::acquire(temp.path()).unwrap();
        assert!(a.edit(&path, &set(true), false, false).is_err());
        assert_eq!(a, before);
        assert_eq!(Groups::read(&path).unwrap(), before);
        drop(guard);
        a.edit(&path, &set(true), false, false).unwrap();
        assert_eq!(Groups::read(&path).unwrap().items.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn releasing_the_edit_lock_does_not_wait_for_a_duplicate_descriptor() {
        let temp = tempfile::tempdir().unwrap();
        let guard = GroupLock::acquire(temp.path()).unwrap();
        // Keep a duplicate alive just as a concurrent fork would before exec.
        let inherited = guard.0.try_clone().unwrap();
        assert!(GroupLock::acquire(temp.path()).is_err());
        drop(guard);
        let next = GroupLock::acquire(temp.path()).unwrap();
        drop(inherited);
        assert!(GroupLock::acquire(temp.path()).is_err());
        drop(next);
    }

    #[test]
    fn refuse_bad_ports_and_keep_corrupt_profile_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("groups.json");
        let mut a = Groups::default();
        for names in [
            vec![],
            vec!["none"],
            vec!["x:y", "x:y"],
            vec!["x:\ny"],
            vec!["x:y"; 33],
        ] {
            let mut input = set(true);
            input.ports = names.into_iter().map(String::from).collect();
            assert!(a.edit(&path, &input, false, false).is_err());
        }
        assert!(!path.exists());
        std::fs::write(&path, vec![b' '; MAX_FILE + 1]).unwrap();
        assert!(a.edit(&path, &set(false), false, false).is_err());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), MAX_FILE as u64 + 1);
        std::fs::write(&path, "{").unwrap();
        assert!(a.edit(&path, &set(false), false, false).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{");
    }
}
