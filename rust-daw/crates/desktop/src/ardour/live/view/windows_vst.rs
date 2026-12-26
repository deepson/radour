// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-15. Only a local confirmation in the GUI can start Wine. Nothing
//! from a session, plugin state, command registry or drop can approve an EXE.
use super::*;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Default)]
pub(super) struct Installer {
    pub open: bool,
    token: Option<Arc<()>>,
    exe: Option<PathBuf>,
    prefix: Option<PathBuf>,
    pending: Option<PathBuf>,
    pub(super) busy: bool,
    can_sync: bool,
    note: String,
}

#[derive(Clone, Debug)]
enum Job {
    Install(PathBuf),
    Discover,
    Sync,
}

fn kit(client: &Path) -> Option<PathBuf> {
    let gpui = client.parent()?.parent()?;
    if gpui.file_name()? != "GPUI" {
        return None;
    }
    Some(gpui.join("host"))
}
fn managed_prefix() -> Option<PathBuf> {
    daw_control::engine::windows_data_home().map(|p| p.join("dawlab9/windows/default/pfx"))
}
fn home_prefix() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".wine"))
}

fn existing_prefix(path: &Path) -> Result<PathBuf, String> {
    let path = path
        .canonicalize()
        .map_err(|_| format!("Не удалось открыть папку {}", path.display()))?;
    if !path
        .to_str()
        .is_some_and(|s| !s.contains([':', ';']) && !s.chars().any(char::is_control))
        || !path.join("system.reg").is_file()
        || !path.join("drive_c").is_dir()
        || path.join("drive_c").is_symlink()
        || !path.join("dosdevices").is_dir()
    {
        return Err(
            "Выберите корневую папку префикса Wine с system.reg, drive_c и dosdevices.".into(),
        );
    }
    Ok(path)
}

impl Installer {
    fn clear_choice(&mut self) {
        self.token = None;
        self.exe = None;
        self.can_sync = false;
    }
    fn select_prefix(&mut self, choice: Option<&Path>) {
        if self.busy {
            return;
        }
        self.clear_choice();
        let path = match choice {
            None => managed_prefix().ok_or_else(|| "Нет папки данных для Radour".to_string()),
            Some(path) => existing_prefix(path),
        };
        match path {
            Ok(p) => {
                self.prefix = Some(p);
                self.note = if self.pending == self.prefix {
                    PENDING_NOTE.into()
                } else {
                    "Нажмите «Найти всё». Выбор сохранится после успешной активации.".into()
                };
            }
            Err(e) => {
                self.prefix = None;
                self.note = e;
            }
        }
    }
}

fn helper(folder: &Path, job: &Job, prefix: &Path, managed: bool) -> Command {
    let mut command = Command::new(folder.join("dawlab-windows"));
    if !managed {
        command.arg("--prefix").arg(prefix);
    }
    match job {
        Job::Install(exe) => {
            if managed {
                command.args(["--prepare-default", "--dxvk", "--vkd3d"]);
            }
            command.arg("--exe").arg(exe);
        }
        Job::Sync => {
            command.arg("--sync");
        }
        Job::Discover => (),
    }
    command.stdin(Stdio::null());
    if let Some(data) = daw_control::engine::windows_data_home() {
        command.env("XDG_DATA_HOME", data);
    }
    command
}

fn scan_native() -> Result<Vec<daw_control::engine::Effect>, String> {
    let program = host::host_dir()
        .ok_or("Не найден хост")?
        .join("dawlab-engine");
    let out = Command::new(program)
        .arg("--scan-native")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Проверка LV2 и VST3 завершилась с ошибкой".into());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "Нет ответа от нативного сканера".into())
}
fn run(job: Job, prefix: &Path) -> Result<(String, bool), String> {
    let folder = std::env::current_exe()
        .ok()
        .and_then(|path| kit(&path))
        .ok_or("Откройте Radour из полного комплекта с Wine")?;
    let managed = managed_prefix().as_deref() == Some(prefix);
    if !managed && existing_prefix(prefix)? != prefix {
        return Err("Папка префикса изменилась. Выберите её заново.".into());
    }
    let mut command = helper(&folder, &job, prefix, managed);
    if matches!(job, Job::Install(_)) {
        // Keep a potentially long running installer's output out of the DAW's memory.
        let status = command
            .stdout(Stdio::null())
            .status()
            .map_err(|e| format!("Не удалось запустить комплектный Wine · {e}"))?;
        return if status.success() {
            Ok((
                "Установщик завершён. Проверьте найденные VST перед включением моста.".into(),
                false,
            ))
        } else {
            Err(format!(
                "Установщик завершился с ошибкой ({status}). Проверьте префикс Wine и журнал терминала."
            ))
        };
    }
    let sync = matches!(job, Job::Sync);

    let isolated = if sync && std::env::var_os("DISPLAY").is_none() {
        Some(host::Screen::connect().map_err(|e| e.to_string())?)
    } else {
        None
    };
    if let Some(screen) = &isolated {
        screen.assign(&mut command);
    }
    let out = command
        .output()
        .map_err(|e| format!("Поиск недоступен · {e}"))?;
    let report: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|_| "Не удалось прочитать отчёт сканера")?;
    if !out.status.success() || report["ok"] != true {
        return Err(report["error"]
            .as_str()
            .unwrap_or("Проверьте установку Wine и префикс")
            .to_owned());
    }
    if report["prefix"].as_str() != prefix.to_str() {
        return Err("Префикс сканера изменился. Повторите поиск.".into());
    }
    let count = report["candidates"].as_u64().unwrap_or(0);
    if sync {
        if report["activated"] != true {
            return Err("Профиль не активирован. Повторите поиск.".into());
        }
        let problem = report["errors"][0].as_str().unwrap_or("");
        Ok((
            format!(
                "В каталоге Windows VST · {}. Пропущено · {}. {problem}",
                report["count"], report["skipped"]
            ),
            false,
        ))
    } else if count == 0 {
        Ok((
            "В этом префиксе плагины не найдены. Проверьте путь или выберите установщик.".into(),
            false,
        ))
    } else {
        Ok((
            format!(
                "Найдено файлов VST · {count}. Активируйте только доверенные плагины. Выбор сохранится после проверки."
            ),
            true,
        ))
    }
}
const PENDING_NOTE: &str = "Префикс сохранён для следующего открытия сессии. Текущая сессия продолжает работать с прежним.";

impl Live {
    pub(super) fn windows_vst(&mut self) {
        self.host.details = false;
        self.host.message.clear();
        self.dismiss_menu();
        self.preferences = None;
        self.manager = None;
        self.reset_modal();
        if self.installer.prefix.is_none() {
            self.installer.prefix = self
                .state
                .as_ref()
                .and_then(|s| s.music.windows_prefix.clone())
                .or_else(managed_prefix);
            self.installer.note.clear();
        }
        self.installer.open = true;
    }
    pub(super) fn hide_installer(&mut self) {
        self.installer.open = false;
        self.installer.clear_choice();
        if !self.installer.busy {
            self.installer.note.clear();
        }
    }
    fn choose_install(&mut self, files: &[PathBuf]) {
        let d = &mut self.installer;
        if d.busy {
            return;
        }
        d.clear_choice();
        if let [folder] = files
            && folder.is_dir()
        {
            d.select_prefix(Some(folder));
            return;
        }
        if d.prefix.is_none() {
            d.note = "Сначала выберите префикс Wine.".into();
            return;
        }
        if let [file] = files
            && file.is_absolute()
            && file
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            && file.is_file()
        {
            d.exe = Some(file.clone());
            d.note = "Проверьте путь и источник файла перед запуском.".into();
        } else {
            d.note = "Выберите один локальный файл .exe".into();
        }
    }
    fn pick_install(&mut self, folder: bool, cx: &mut Context<Self>) {
        if self.installer.busy {
            return;
        }
        self.installer.clear_choice();
        let token = Arc::new(());
        self.installer.token = Some(token.clone());
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(
                if folder {
                    "Выбрать префикс Wine"
                } else {
                    "Выбрать установщик Windows"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let files = picker.await;
            let _ = this.update(cx, |v, cx| {
                if v.installer
                    .token
                    .as_ref()
                    .is_some_and(|id| Arc::ptr_eq(id, &token))
                {
                    v.installer.token = None;
                    match files {
                        Ok(Ok(Some(files))) => v.choose_install(&files),
                        Ok(Ok(None)) => (),
                        _ => {
                            v.installer.note =
                                "Перетащите сюда папку префикса или установщик EXE.".into()
                        }
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn start_installer(&mut self, job: Job, cx: &mut Context<Self>) {
        let d = &mut self.installer;
        if !d.open || d.busy || matches!(job, Job::Sync) && !d.can_sync {
            return;
        }
        if self.arming
            || self
                .state
                .as_ref()
                .is_some_and(|s| s.punch.is_some() || s.snap.session.transport.exporting())
        {
            d.note = "Сначала завершите запись или экспорт".into();
            return;
        }
        let Some(prefix) = d.prefix.clone() else {
            d.note = "Сначала выберите префикс Wine.".into();
            return;
        };
        d.busy = true;
        d.clear_choice();
        d.note = match job {
            Job::Install(_) => "Подготовка Wine и запуск EXE…",
            Job::Discover => "Параллельный поиск LV2, VST3 и Windows VST…",
            Job::Sync => "Проверка VST в отдельных процессах Wine…",
        }
        .into();
        let sync = matches!(job, Job::Sync);
        let search = matches!(job, Job::Discover);
        let task = cx.background_spawn(async move {
            let native = (!matches!(job, Job::Install(_))).then(|| std::thread::spawn(scan_native));
            let result = run(job, &prefix);
            let scan = native.map(|t| {
                t.join()
                    .unwrap_or_else(|_| Err("Сбой нативного сканера".into()))
            });
            (prefix, result, scan)
        });
        cx.spawn(async move |this, cx| {
            let (prefix, result, scan) = task.await;
            let refresh = sync && result.is_ok();
            let (mut note, can_sync) = result.unwrap_or_else(|e| (e, false));
            let _ = this.update(cx, |v, cx| {
                if let Some(scan) = scan {
                    match scan {
                        Ok(list) => {
                            let lv2 = list.iter().filter(|e| e.format == "LV2").count();
                            note = format!("LV2 · {lv2}    VST3 · {}    {note}", list.len() - lv2);
                            if search {
                                v.scanned_native(list)
                            }
                        }
                        Err(e) => note = format!("{e} · {note}"),
                    }
                }
                let pending = refresh
                    && v.state.as_ref().is_some_and(|s| {
                        s.music.windows_used && s.music.windows_prefix.as_ref() != Some(&prefix)
                    });
                if refresh {
                    v.installer.pending = pending.then_some(prefix);
                }
                if pending {
                    note = PENDING_NOTE.into();
                }
                v.installer.busy = false;
                v.installer.note = note.clone();
                v.installer.can_sync = can_sync;
                v.status = note;
                if refresh && !pending {
                    v.send(Action::Console(json!({"op":"console.windows_refresh"})));
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn installer_view(&self, cx: &Context<Self>) -> Div {
        if self.host.details {
            return self.host_panel(cx);
        }
        let d = &self.installer;
        let note = if d.note.is_empty() && d.pending.is_some() && d.pending == d.prefix {
            PENDING_NOTE.to_owned()
        } else {
            d.note.clone()
        };
        let managed = d.prefix.is_some() && d.prefix == managed_prefix();
        let home = d.prefix.is_some() && d.prefix == home_prefix();
        let selected = d
            .prefix
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Выберите папку префикса Wine".into());
        let path = d
            .exe
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| {
                "Перетащите сюда папку префикса или установщик Windows (.exe)".into()
            });
        let target =
            self.state.as_ref().and_then(|s| {
                if d.busy
                    || d.prefix.is_none()
                    || s.music.windows_prefix != d.prefix
                    || !s.music.effects.iter().any(|e| {
                        e.format.starts_with("Windows ") && !self.views.current.hidden(e.key)
                    })
                {
                    return None;
                }
                self.selected_strip(s)
                    .map(|r| (r.id.clone(), r.name.chars().take(32).collect::<String>()))
            });
        let c = self.colors();
        let cinema = self.cinema();
        let path_label = |id: &'static str, text: String| {
            let full = SharedString::from(text);
            label(full.clone(), INK)
                .text_size(px(12.))
                .truncate()
                .id(id)
                .tooltip(move |_, cx| cx.new(|_| icons::Hint(full.clone())).into())
        };
        let offset = self.dialog_offset(655., 389., true);
        let panel = stack()
            .relative()
            .left(offset.x).top(offset.y)
            .w(px(655.))
            .bg(rgb(surface(BAR)))
            .when(cinema, |b| b.rounded_b(px(6.)).border_1().border_color(rgb(c.edge)))
            .p_3()
            .gap_2()
            .shadow_lg()
            .child(self.dialog_title(cx, "Поиск плагинов и установка Windows VST", Live::hide_installer))
            .child(pack()
                .child(label("Префикс   ", MUTED))
                .child(tool(cx, "win-standard", "Radour", managed, |v, _, cx| {
                    v.installer.select_prefix(None);
                    cx.notify();
                }))
                .child(tool(cx, "win-home", "~/.wine", home, |v, _, cx| {
                    if let Some(folder) = home_prefix() {
                        v.installer.select_prefix(Some(&folder));
                    }
                    cx.notify();
                }))
                .child(tool(cx, "win-folder", "Другая папка…", d.prefix.is_some() && !managed && !home, |v, _, cx| v.pick_install(true, cx))))
            .child(path_label("prefix-path", selected))
            .child(label(if managed {
                "При поиске файлы читаются. При создании префикса Radour установит DXVK и VKD3D."
            } else {
                "Активация и запуск EXE могут изменить префикс Wine. Заранее сделайте копию."
            }, GOLD).text_size(px(12.)))
            .child(label("Запускайте только доверенные EXE и плагины. У них есть доступ к вашим файлам Linux.", INK).text_size(px(12.)))
            .child(div().p_2().bg(rgb(surface(BLACK))).border_1()
                .border_color(rgb(if cinema { c.edge } else { MUTED }))
                .when(cinema, |b| b.rounded(px(4.)))
                .child(path_label("installer-path", path)))
            // Keep the search target stationary. A double-click cannot become confirmation.
            .child(pack()
                .child(tool(cx, "win-pick", "Выбрать EXE…", false, |v, _, cx| v.pick_install(false, cx)))
                .when(d.exe.is_some(), |b| b.child(tool(cx, "win-install", "Запустить этот EXE", true, |v, _, cx| {
                    if let Some(file) = v.installer.exe.clone() {
                        v.start_installer(Job::Install(file), cx)
                    }
                })))
                .child(div().flex_1())
                .child(tool(cx, "win-find", "Найти всё", false, |v, _, cx| v.start_installer(Job::Discover, cx)))
                .child(tool(cx, "win-sync", "Активировать профиль", false, |v, _, cx| v.start_installer(Job::Sync, cx))
                    .when(!d.can_sync, |b| b.opacity(0.48).cursor_default())))
            .child(div().id("scan-note").h(px(38.)).overflow_y_scroll()
                .child(label(note, if d.busy { GREEN } else { GOLD }).text_size(px(12.)).line_height(px(17.))))
            .child(pack().h(px(21.)).when_some(target, |panel, (route, name)| {
                panel.child(tool(cx, "win-add", format!("Добавить в канал «{name}»…"), true, move |v, _, cx| {
                    v.hide_installer();
                    v.choose_chain(route.clone(), false, "Windows".into());
                    cx.notify();
                }))
            }))
            .child(label("Для открытия окна дважды щёлкните по вставке Windows в микшере.", INK))
            .child(pack().h(px(20.))
                .child(label(if self.host.settings.thumbnails {
                    "Для миниатюр при поиске откроются окна нативных плагинов."
                } else {
                    "LV2  ·  VST3  ·  Windows VST2 / VST3 x64"
                }, MUTED).text_size(px(12.)).flex_1().min_w_0().truncate())
                .child(tool(cx, "host-settings", "Настроить хост…", false, |v, _, _| v.host.details=true)))
            .drag_over::<ExternalPaths>(move |b, _, _, _| b.bg(rgb(if cinema { c.hot() } else { 0x364c43 })))
            .on_drop(cx.listener(|v, item: &ExternalPaths, _, cx| {
                v.choose_install(item.paths());
                cx.notify();
            }));
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000060))
            .child(panel)
    }
}
#[cfg(test)]
mod tests {
    use super::{Arc, Installer, Job, Path, helper, kit};
    #[test]
    fn external_install_never_prepares_or_replaces_the_runtime() {
        let p = Path::new("/prefix with spaces");
        let folder = Path::new("/studio/bin");
        let install = Job::Install("/setup.exe".into());
        let args = |job: &Job, managed| {
            helper(folder, job, p, managed)
                .get_args()
                .map(|a| a.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(&install, false),
            ["--prefix", "/prefix with spaces", "--exe", "/setup.exe"]
        );
        assert_eq!(
            args(&install, true),
            [
                "--prepare-default",
                "--dxvk",
                "--vkd3d",
                "--exe",
                "/setup.exe"
            ]
        );
        assert_eq!(
            args(&Job::Sync, false),
            ["--prefix", "/prefix with spaces", "--sync"]
        );
        assert_eq!(
            args(&Job::Discover, false),
            ["--prefix", "/prefix with spaces"]
        );
    }
    #[test]
    fn changing_prefix_invalidates_previous_confirmation() {
        let mut d = Installer {
            token: Some(Arc::new(())),
            exe: Some("/setup.exe".into()),
            can_sync: true,
            prefix: Some("/old".into()),
            ..Installer::default()
        };
        d.select_prefix(Some(Path::new("/")));
        assert!(d.prefix.is_none() && d.token.is_none() && d.exe.is_none() && !d.can_sync);
    }
    #[test]
    fn bundled_windows_helper_is_in_gpui() {
        assert_eq!(
            kit(Path::new("/Studio/local/GPUI/bin/daw-lab")).unwrap(),
            Path::new("/Studio/local/GPUI/host")
        );
        assert!(kit(Path::new("/tmp/target/debug/daw-lab")).is_none());
    }
}
