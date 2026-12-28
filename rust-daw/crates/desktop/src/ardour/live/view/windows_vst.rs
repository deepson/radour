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
    runtime: Option<ExternalRuntime>,
    pending: Option<PathBuf>,
    pub(super) busy: bool,
    can_sync: bool,
    quarantined: u64,
    files: Vec<Scanned>,
    report: bool,
    review: Option<String>,
    note: String,
}

#[derive(serde::Deserialize)]
struct Scanned {
    title: String,
    path: String,
    failed: bool,
}

#[derive(Default)]
struct ScanResult {
    note: String,
    can_sync: bool,
    quarantined: u64,
    files: Vec<Scanned>,
    review: Option<String>,
}

#[derive(Clone, Debug)]
enum Job {
    Install(PathBuf),
    Discover,
    Sync,
    Retry,
}

#[derive(Clone, Debug)]
struct ExternalRuntime {
    entry: PathBuf,
    proton: bool,
}

impl ExternalRuntime {
    fn select(entry: &Path) -> Result<Self, String> {
        let proton = match entry.file_name().and_then(|n| n.to_str()) {
            Some("wine" | "wine64") => false,
            Some("proton") => true,
            _ => return Err(crate::tr("Выберите bin/wine, bin/wine64 или файл proton.").into()),
        };
        if !entry.is_absolute() || !entry.is_file() || entry.to_str().is_none() {
            return Err(crate::tr("Проверьте путь к загрузчику.").into());
        }
        Ok(Self {
            entry: entry.to_owned(),
            proton,
        })
    }

    fn apply(&self, command: &mut Command, job: &Job, managed: bool) -> Result<(), String> {
        if managed || matches!(job, Job::Install(_)) {
            return Err(crate::tr(
                "Для своего Wine выберите отдельный готовый префикс и поиск VST.",
            )
            .into());
        }
        command
            .arg(if self.proton { "--proton" } else { "--wine" })
            .arg(&self.entry);
        Ok(())
    }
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
    let path = path.canonicalize().map_err(|_| {
        crate::i18n::message(
            "Не удалось открыть папку {}",
            &[format_args!("{}", path.display())],
        )
    })?;
    if !path
        .to_str()
        .is_some_and(|s| !s.contains([':', ';']) && !s.chars().any(char::is_control))
        || !path.join("system.reg").is_file()
        || !path.join("drive_c").is_dir()
        || path.join("drive_c").is_symlink()
        || !path.join("dosdevices").is_dir()
    {
        return Err(crate::tr(
            "Выберите корневую папку префикса Wine с system.reg, drive_c и dosdevices.",
        )
        .into());
    }
    Ok(path)
}

impl Installer {
    fn clear_choice(&mut self) {
        self.token = None;
        self.exe = None;
        self.can_sync = false;
        self.quarantined = 0;
        self.files.clear();
        self.report = false;
        self.review = None;
    }
    fn select_prefix(&mut self, choice: Option<&Path>) {
        if self.busy {
            return;
        }
        self.clear_choice();
        self.runtime = None;
        let path = match choice {
            None => {
                managed_prefix().ok_or_else(|| crate::tr("Нет папки данных для Radour").to_string())
            }
            Some(path) => existing_prefix(path),
        };
        match path {
            Ok(p) => {
                self.prefix = Some(p);
                self.note = if self.pending == self.prefix {
                    PENDING_NOTE.into()
                } else {
                    crate::tr("Нажмите «Найти всё». Выбор сохранится после успешной активации.")
                        .into()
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
        Job::Sync | Job::Retry => {
            command.arg("--sync");
            if matches!(job, Job::Retry) {
                command.arg("--retry-failed");
            }
        }
        Job::Discover => (),
    }
    command.stdin(Stdio::null());
    if let Some(data) = daw_control::engine::windows_data_home() {
        command.env("XDG_DATA_HOME", data);
    }
    command
}

// Catalog discovery runs concurrently with the Wine helper. A dead native
// scanner must not leave the confirmation UI busy, even if it fills its pipe.
fn native_output(
    cmd: &mut Command,
    budget: std::time::Duration,
    limit: usize,
) -> Result<Vec<u8>, String> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::{ErrorKind, Read};

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut pipe = child.stdout.take().ok_or(crate::tr("Нет канала сканера"))?;
        fcntl_getfl(&pipe)
            .and_then(|flags| fcntl_setfl(&pipe, flags | OFlags::NONBLOCK))
            .map_err(|e| e.to_string())?;
        let start = std::time::Instant::now();
        let mut bytes = Vec::new();
        let mut buf = [0; 16384];
        while start.elapsed() < budget {
            match pipe.read(&mut buf) {
                Ok(0) => {
                    if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                        if status.success() {
                            return Ok(bytes);
                        }
                        return Err(crate::i18n::message(
                            "Сбой сканера LV2 и VST3 ({status})",
                            &[format_args!("{status}")],
                        ));
                    }
                }
                Ok(n) => {
                    if bytes.len() + n > limit {
                        return Err(crate::tr("Слишком большой ответ сканера LV2 и VST3").into());
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(e) => return Err(e.to_string()),
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(crate::tr("Сканер LV2 и VST3 не ответил вовремя").into())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn scan_native() -> Result<Vec<daw_control::engine::Effect>, String> {
    let program = host::host_dir()
        .ok_or(crate::tr("Не найден хост"))?
        .join("dawlab-engine");
    let out = native_output(
        Command::new(program).arg("--scan-native"),
        std::time::Duration::from_secs(90),
        8 * 1024 * 1024,
    )?;
    serde_json::from_slice(&out).map_err(|_| crate::tr("Нет ответа от нативного сканера").into())
}
fn run(
    job: Job,
    prefix: &Path,
    review: Option<String>,
    runtime: Option<ExternalRuntime>,
) -> Result<ScanResult, String> {
    let folder = std::env::current_exe()
        .ok()
        .and_then(|path| kit(&path))
        .ok_or(crate::tr("Откройте Radour из полного комплекта с Wine"))?;
    let managed = managed_prefix().as_deref() == Some(prefix);
    if !managed && existing_prefix(prefix)? != prefix {
        return Err(crate::tr("Папка префикса изменилась. Выберите её заново.").into());
    }
    let mut command = helper(&folder, &job, prefix, managed);
    if let Some(loader) = &runtime {
        loader.apply(&mut command, &job, managed)?;
    }
    if matches!(job, Job::Install(_)) {
        // Keep a potentially long running installer's output out of the DAW's memory.
        let status = command.stdout(Stdio::null()).status().map_err(|e| {
            crate::i18n::message(
                "Не удалось запустить комплектный Wine · {e}",
                &[format_args!("{e}")],
            )
        })?;
        return if status.success() {
            Ok(ScanResult {
                note: crate::tr(
                    "Установщик завершён. Проверьте найденные VST перед включением моста.",
                )
                .into(),
                ..Default::default()
            })
        } else {
            Err(crate::i18n::message(
                "Установщик завершился с ошибкой ({status}). Проверьте префикс Wine и журнал терминала.",
                &[format_args!("{status}")],
            ))
        };
    }
    let sync = matches!(job, Job::Sync | Job::Retry);
    if sync {
        command
            .arg("--review")
            .arg(review.ok_or(crate::tr("Повторите поиск перед активацией"))?);
    }

    let isolated = if sync && std::env::var_os("DISPLAY").is_none() {
        Some(host::Screen::connect().map_err(|e| e.to_string())?)
    } else {
        None
    };
    if let Some(screen) = &isolated {
        screen.assign(&mut command);
    }
    let out = command
        .arg("--details")
        .output()
        .map_err(|e| crate::i18n::message("Поиск недоступен · {e}", &[format_args!("{e}")]))?;
    let mut report: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| crate::tr("Не удалось прочитать отчёт сканера"))?;
    if !out.status.success() || report["ok"] != true {
        return Err(report["error"]
            .as_str()
            .unwrap_or(crate::tr("Проверьте установку Wine и префикс"))
            .to_owned());
    }
    if report["prefix"].as_str() != prefix.to_str() {
        return Err(crate::tr("Префикс сканера изменился. Повторите поиск.").into());
    }
    let count = report["candidates"].as_u64().unwrap_or(0);
    let quarantined = report["quarantined"].as_u64().unwrap_or(0);
    let files = serde_json::from_value(report["files"].take())
        .map_err(|_| crate::tr("Не удалось прочитать список VST"))?;
    if sync {
        if report["activated"] != true {
            return Err(crate::tr("Профиль не активирован. Повторите поиск.").into());
        }
        let problem = report["errors"][0].as_str().unwrap_or("");
        Ok(ScanResult {
            note: crate::i18n::message(
                "В каталоге Windows VST · {}. Пропущено · {}. В карантине · {quarantined}. {problem}",
                &[
                    format_args!("{}", report["count"]),
                    format_args!("{}", report["skipped"]),
                    format_args!("{quarantined}"),
                    format_args!("{problem}"),
                ],
            ),
            files,
            ..Default::default()
        })
    } else if report["needs_runtime"] == true {
        Ok(ScanResult {
            note: crate::tr(
                "Для этого префикса уже выбран свой Wine или Proton. Укажите его перед поиском.",
            )
            .into(),
            files,
            ..Default::default()
        })
    } else if count == 0 {
        Ok(ScanResult {
            note: crate::tr(
                "В этом префиксе плагины не найдены. Проверьте путь или выберите установщик.",
            )
            .into(),
            ..Default::default()
        })
    } else {
        Ok(ScanResult {
            note: crate::i18n::message(
                "Файлов VST · {count}. В прошлом сканировании в карантине · {quarantined}. Активируйте только доверенные плагины.",
                &[format_args!("{count}"), format_args!("{quarantined}")],
            ),
            can_sync: true,
            quarantined,
            files,
            review: Some(
                report["review"]
                    .as_str()
                    .ok_or(crate::tr("Повторите поиск VST"))?
                    .to_owned(),
            ),
        })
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
            d.note = crate::tr("Сначала выберите префикс Wine.").into();
            return;
        }
        if d.runtime.is_some() {
            d.note =
                crate::tr("Со своим Wine и Proton доступны поиск и активация в готовом префиксе.")
                    .into();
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
            d.note = crate::tr("Проверьте путь и источник файла перед запуском.").into();
        } else {
            d.note = crate::tr("Выберите один локальный файл .exe").into();
        }
    }
    fn pick_install(&mut self, folder: bool, cx: &mut Context<Self>) {
        self.pick_windows_file(folder, false, cx)
    }
    fn pick_windows_file(&mut self, folder: bool, runtime: bool, cx: &mut Context<Self>) {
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
                    crate::tr("Выбрать префикс Wine")
                } else if runtime {
                    crate::tr("Выбрать bin/wine, bin/wine64 или proton")
                } else {
                    crate::tr("Выбрать установщик Windows")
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
                        Ok(Ok(Some(files))) if runtime => {
                            let d = &mut v.installer;
                            if let [path] = files.as_slice() {
                                match ExternalRuntime::select(path) {
                                    Ok(loader) => {
                                        d.note = crate::tr("Проверьте загрузчик и префикс. Поиск не запускает Wine.").into();
                                        d.runtime = Some(loader);
                                    }
                                    Err(e) => d.note = e,
                                }
                            }
                        }
                        Ok(Ok(Some(files))) => v.choose_install(&files),
                        Ok(Ok(None)) => (),
                        _ if runtime => v.installer.note = crate::tr("Не удалось открыть выбор загрузчика.").into(),
                        _ => {
                            v.installer.note =
                                crate::tr("Перетащите сюда папку префикса или установщик EXE.").into()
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
        if !d.open
            || d.busy
            || matches!(job, Job::Sync | Job::Retry) && !d.can_sync
            || matches!(job, Job::Retry) && d.quarantined == 0
        {
            return;
        }
        if self.arming
            || self
                .state
                .as_ref()
                .is_some_and(|s| s.punch.is_some() || s.snap.session.transport.exporting())
        {
            d.note = crate::tr("Сначала завершите запись или экспорт").into();
            return;
        }
        let Some(prefix) = d.prefix.clone() else {
            d.note = crate::tr("Сначала выберите префикс Wine.").into();
            return;
        };
        d.busy = true;
        let runtime = d.runtime.clone();
        let review = d.review.take();
        d.clear_choice();
        d.note = match job {
            Job::Install(_) => crate::tr("Подготовка Wine и запуск EXE…"),
            Job::Discover => crate::tr("Параллельный поиск LV2, VST3 и Windows VST…"),
            Job::Sync => crate::tr("Проверка VST в отдельных процессах Wine…"),
            Job::Retry => crate::tr("Повторная проверка VST, включая карантин…"),
        }
        .into();
        let sync = matches!(job, Job::Sync | Job::Retry);
        let search = matches!(job, Job::Discover);
        let task = cx.background_spawn(async move {
            let native = (!matches!(job, Job::Install(_))).then(|| std::thread::spawn(scan_native));
            let result = run(job, &prefix, review, runtime);
            let scan = native.map(|t| {
                t.join()
                    .unwrap_or_else(|_| Err(crate::tr("Сбой нативного сканера").into()))
            });
            (prefix, result, scan)
        });
        cx.spawn(async move |this, cx| {
            let (prefix, result, scan) = task.await;
            let refresh = sync && result.is_ok();
            let ScanResult {
                mut note,
                can_sync,
                quarantined,
                files,
                review,
            } = result.unwrap_or_else(|note| ScanResult {
                note,
                ..Default::default()
            });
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
                if v.installer.open {
                    v.installer.can_sync = can_sync;
                    v.installer.quarantined = quarantined;
                    v.installer.files = files;
                    v.installer.review = review;
                }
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
        if d.report {
            return self.scan_report(cx);
        }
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
            .unwrap_or_else(|| crate::tr("Выберите папку префикса Wine").into());
        let path = d
            .runtime
            .as_ref()
            .map(|r| {
                format!(
                    "{} · {}",
                    if r.proton {
                        crate::tr("Wine из Proton")
                    } else {
                        "Wine"
                    },
                    r.entry.display()
                )
            })
            .or_else(|| d.exe.as_ref().map(|p| p.to_string_lossy().to_string()))
            .unwrap_or_else(|| {
                crate::tr("Перетащите сюда папку префикса или установщик Windows (.exe)").into()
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
            .child(self.dialog_title(cx, crate::tr("Поиск плагинов и установка Windows VST"), Live::hide_installer))
            .child(pack()
                .child(label(crate::tr("Префикс   "), MUTED))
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
                .child(tool(cx, "win-folder", crate::tr("Другая папка…"), d.prefix.is_some() && !managed && !home, |v, _, cx| v.pick_install(true, cx)))
                .when(d.prefix.is_some() && !managed, |b| b.child(div().flex_1())
                    .child(tool(cx, "win-runtime", "Wine / Proton…", d.runtime.is_some(), |v, _, cx| v.pick_windows_file(false, true, cx)))))
            .child(path_label("prefix-path", selected))
            .child(label(if managed {
                crate::tr("При поиске файлы читаются. При создании префикса Radour установит DXVK и VKD3D.")
            } else {
                crate::tr("Активация и запуск EXE могут изменить префикс Wine. Заранее сделайте копию.")
            }, GOLD).text_size(px(12.)))
            .child(label(crate::tr("Загрузчик, EXE и плагины получают доступ к файлам Linux. Проверяйте их источник."), INK).text_size(px(12.)))
            .child(div().p_2().bg(rgb(surface(BLACK))).border_1()
                .border_color(rgb(if cinema { c.edge } else { MUTED }))
                .when(cinema, |b| b.rounded(px(4.)))
                .child(path_label("installer-path", path)))
            // Keep the search target stationary. A double-click cannot become confirmation.
            .child(pack()
                .when(d.runtime.is_none(), |b| b.child(tool(cx, "win-pick", crate::tr("Выбрать EXE…"), false, |v, _, cx| v.pick_install(false, cx))))
                .when(d.runtime.is_some(), |b| b.child(tool(cx, "win-reset-loader", crate::tr("Wine из комплекта"), false, |v, _, cx| {
                    if !v.installer.busy {
                        v.installer.clear_choice();
                        v.installer.runtime = None;
                        v.installer.note = crate::tr("Повторите поиск.").into();
                        cx.notify();
                    }
                })))
                .when(d.exe.is_some(), |b| b.child(tool(cx, "win-install", crate::tr("Запустить этот EXE"), true, |v, _, cx| {
                    if let Some(file) = v.installer.exe.clone() {
                        v.start_installer(Job::Install(file), cx)
                    }
                })))
                .child(div().flex_1())
                .child(tool(cx, "win-find", crate::tr("Найти всё"), false, |v, _, cx| v.start_installer(Job::Discover, cx)))
                .child(tool(cx, "win-sync", crate::tr("Активировать профиль"), false, |v, _, cx| v.start_installer(Job::Sync, cx))
                    .when(!d.can_sync, |b| b.opacity(0.48).cursor_default())))
            .child(div().id("scan-note").h(px(38.)).overflow_y_scroll()
                .child(label(note, if d.busy { GREEN } else { GOLD }).text_size(px(12.)).line_height(px(17.))))
            .child(pack().h(px(21.)).when_some(target, |panel, (route, name)| {
                panel.child(tool(cx, "win-add", crate::i18n::message("Добавить в канал «{name}»…", &[format_args!("{name}")]), true, move |v, _, cx| {
                    v.hide_installer();
                    v.choose_chain(route.clone(), false, "Windows".into());
                    cx.notify();
                }))
            }).child(div().flex_1()).when(!d.files.is_empty(), |row| {
                row.child(tool(cx, "win-report", crate::tr("Файлы и ошибки…"), false, |v, _, cx| {
                    v.installer.report = true;
                    cx.notify();
                }))
            }))
            .child(pack().h(px(20.)).when(d.can_sync && d.quarantined > 0, |panel| {
                panel.child(tool(cx, "win-retry", crate::tr("Активировать с перепроверкой карантина"), true,
                    |v, _, cx| v.start_installer(Job::Retry, cx)))
            }).when(!d.can_sync || d.quarantined == 0, |panel| {
                panel.child(label(crate::tr("Для открытия окна дважды щёлкните по вставке Windows в микшере."), INK))
            }))
            .child(pack().h(px(20.))
                .child(label(if self.host.settings.thumbnails {
                    crate::tr("Для миниатюр при поиске откроются окна нативных плагинов.")
                } else {
                    "LV2  ·  VST3  ·  Windows VST2 / VST3 x64"
                }, MUTED).text_size(px(12.)).flex_1().min_w_0().truncate())
                .child(tool(cx, "host-settings", crate::tr("Настроить хост…"), false, |v, _, _| v.host.details=true)))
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

    fn scan_report(&self, cx: &Context<Self>) -> Div {
        let count = self.installer.files.len();
        let list = uniform_list(
            "scan-files",
            count,
            cx.processor(move |v, range: std::ops::Range<usize>, _, _| {
                range
                    .filter_map(|i| {
                        let f = v.installer.files.get(i)?;
                        let path = SharedString::from(f.path.clone());
                        Some(
                            stack()
                                .h(px(44.))
                                .min_w_0()
                                .px_2()
                                .justify_center()
                                .child(
                                    label(f.title.clone(), if f.failed { GOLD } else { INK })
                                        .truncate(),
                                )
                                .child(
                                    label(path.clone(), MUTED)
                                        .text_size(px(12.))
                                        .truncate()
                                        .id(("scan-path", i))
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| icons::Hint(path.clone())).into()
                                        }),
                                ),
                        )
                    })
                    .collect::<Vec<Div>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .bg(rgb(surface(BLACK)));
        let panel = stack()
            .w(px(655.))
            .h(px(389.))
            .p_3()
            .gap_2()
            .bg(rgb(surface(BAR)))
            .shadow_lg()
            .child(self.dialog_title(cx, crate::tr("Файлы Windows VST"), Live::hide_installer))
            .child(label(
                crate::i18n::message(
                    "Найдено {count}  ·  Данные последней проверки  ·  Пути от диска C",
                    &[format_args!("{count}")],
                ),
                MUTED,
            ))
            .child(list)
            .child(pack().child(tool(
                cx,
                "scan-back",
                crate::tr("Вернуться к поиску"),
                true,
                |v, _, cx| {
                    v.installer.report = false;
                    cx.notify();
                },
            )));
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
    fn portable_runtime_is_only_for_an_explicit_existing_prefix() {
        use super::{Command, ExternalRuntime};
        assert!(ExternalRuntime::select(Path::new("/usr/bin/true")).is_err());
        for (proton, flag) in [(false, "--wine"), (true, "--proton")] {
            let loader = ExternalRuntime {
                entry: Path::new("/test bundle/bin/wine").to_owned(),
                proton,
            };
            let mut command = Command::new("dawlab-windows");
            assert!(loader.apply(&mut command, &Job::Sync, true).is_err());
            assert!(
                loader
                    .apply(&mut command, &Job::Install("/setup.exe".into()), false)
                    .is_err()
            );
            assert_eq!(command.get_args().count(), 0);
            loader.apply(&mut command, &Job::Discover, false).unwrap();
            let mut args = command.get_args();
            assert_eq!(args.next().unwrap(), flag);
            assert_eq!(args.next().unwrap(), loader.entry);
        }
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn bound_native_scanner_time_output_and_exit() {
        use super::{Command, native_output};
        use std::time::{Duration, Instant};
        let budget = Duration::from_secs(3);
        let data = native_output(Command::new("/usr/bin/printf").arg("[]"), budget, 2);
        assert_eq!(data.unwrap(), b"[]");
        assert!(native_output(&mut Command::new("/usr/bin/false"), budget, 16).is_err());
        assert!(
            native_output(&mut Command::new("/usr/bin/yes"), budget, 32)
                .unwrap_err()
                .contains("большой ответ")
        );
        let start = Instant::now();
        let result = native_output(
            Command::new("/usr/bin/sleep").arg("10"),
            Duration::from_millis(100),
            32,
        );
        assert!(result.unwrap_err().contains("вовремя"));
        assert!(start.elapsed() < budget);
    }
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
            args(&Job::Retry, false),
            [
                "--prefix",
                "/prefix with spaces",
                "--sync",
                "--retry-failed"
            ]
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
            quarantined: 1,
            review: Some("old".into()),
            prefix: Some("/old".into()),
            ..Installer::default()
        };
        d.select_prefix(Some(Path::new("/")));
        assert!(d.prefix.is_none() && d.token.is_none() && d.exe.is_none() && !d.can_sync);
        assert_eq!(d.quarantined, 0);
        assert!(d.review.is_none());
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
