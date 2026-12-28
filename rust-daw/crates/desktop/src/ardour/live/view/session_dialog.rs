// SPDX-License-Identifier: GPL-3.0-or-later
//! SES-01. Use a separate owner and GPUI process. Each instance has one
//! graph, one undo history and its own Lua or stdio channel.
use super::super::startup::{self, Recent, Source};
use super::*;
use std::process::{Command, Stdio};

pub(super) struct Dialog {
    token: Arc<()>,
    tab: usize,
    rows: Vec<Recent>,
    cursor: usize,
    name: String,
    selected: bool,
    file: Option<PathBuf>,
    error: String,
    scanning: bool,
    rescue: Rescue,
}

#[derive(Default)]
struct Rescue {
    working: bool,
    done: Option<(PathBuf, usize, usize)>,
    out: Option<PathBuf>,
}

fn is_journal(file: &std::path::Path) -> bool {
    matches!(
        file.file_name().and_then(|f| f.to_str()),
        Some("capture.json" | ".dawlab-recording.json")
    )
}

impl Dialog {
    fn journal(&self) -> Option<&PathBuf> {
        self.file
            .as_ref()
            .filter(|p| self.tab == 1 && is_journal(p))
    }
    fn rescue_label(&self) -> &'static str {
        if self.rescue.working {
            crate::tr("Извлекаю…")
        } else if self.rescue.done.is_some() {
            crate::tr("Показать отчёт")
        } else {
            crate::tr("Извлечь каналы")
        }
    }
    fn action_label(&self) -> &'static str {
        if self.tab == 2 {
            crate::tr("Создать")
        } else if self.journal().is_some() {
            self.rescue_label()
        } else {
            crate::tr("Открыть")
        }
    }
}

fn age(modified: u64) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let t = now.saturating_sub(modified);
    match t {
        0..60 => crate::tr("только что").into(),
        60..3600 => crate::i18n::message("{} мин назад", &[format_args!("{}", t / 60)]),
        3600..86400 => crate::i18n::message("{} ч назад", &[format_args!("{}", t / 3600)]),
        _ => crate::i18n::message("{} дн назад", &[format_args!("{}", t / 86400)]),
    }
}
impl Dialog {
    pub(super) fn page_name(&self) -> &'static str {
        ["recent", "open_session", "new_session"][self.tab]
    }
    pub fn status(&self) -> Value {
        json!({"page":(["recent","open","new"][self.tab]),"name":self.name,"count":self.rows.len(),"scanning":self.scanning,
        "recent":self.rows.get(self.cursor).map(|r|r.key.as_str()),"chosen":self.file.is_some(), "journal":self.journal().is_some(), "extracting":self.rescue.working, "extracted":self.rescue.done.as_ref().map(|(_,saved,total)| json!({"saved":saved,"total":total}))})
    }
    fn step(&mut self, by: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(by)
            .min(self.rows.len().saturating_sub(1));
    }
    fn source(&self) -> Option<Source> {
        match self.tab {
            0 => Some(Source::Existing(self.rows.get(self.cursor)?.file.clone())),
            1 if self.journal().is_some() => None,
            1 => self.file.clone().map(Source::Existing),
            _ => startup::valid_name(&self.name).then(|| Source::Empty(self.name.clone())),
        }
    }
    fn list(&self, cx: &Context<Live>) -> Div {
        let mut list = stack()
            .p_1()
            .h(px(213.))
            .bg(dialog_style::entry(BLACK))
            .overflow_hidden()
            .child(
                pack()
                    .child(label(crate::tr("Название снимка"), MUTED).flex_1())
                    .child(label(crate::tr("Копия"), MUTED).w(px(76.)))
                    .child(label(crate::tr("Изменён"), MUTED).w(px(100.))),
            );
        if self.rows.is_empty() {
            list = list.child(
                label(
                    if self.scanning {
                        crate::tr("Обновляю список…")
                    } else {
                        crate::tr("Нет закрытых сессий в папке рабочих копий")
                    },
                    INK,
                )
                .mt_4(),
            );
        }
        let top = self.cursor.saturating_sub(7);
        for (i, item) in self.rows.iter().enumerate().skip(top).take(8) {
            let on = i == self.cursor;
            list = list.child(
                pack()
                    .w_full()
                    .h(px(22.))
                    .flex_none()
                    .when(on, |b| b.bg(dialog_style::selected(0x48839b)))
                    .hover(|b| b.bg(dialog_style::selected(0x345874)))
                    .child(label(item.name.clone(), INK).flex_1().min_w_0().truncate())
                    .child(label(item.key[7..].to_string(), INK).w(px(76.)))
                    .child(label(age(item.modified), INK).w(px(100.)))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            if let Some(d) = &mut v.session_dialog {
                                d.cursor = i;
                            }
                            if e.click_count == 2 {
                                v.launch_session(cx)
                            }
                            cx.notify()
                        }),
                    ),
            );
        }
        list.on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
            cx.stop_propagation();
            if let Some(d) = &mut v.session_dialog {
                d.step(if f32::from(e.delta.pixel_delta(px(22.)).y) > 0. {
                    -3
                } else {
                    3
                });
                cx.notify()
            }
        }))
    }
    pub fn draw(&self, v: &Live, cx: &Context<Live>) -> Div {
        let mut tabs = stack().gap_1().w(px(92.)).flex_none().child(
            label("Radour", GOLD)
                .font_weight(FontWeight::SEMIBOLD)
                .text_center()
                .mb_2(),
        );
        for (i, name) in [
            crate::tr("Недавние"),
            crate::tr("Открыть"),
            crate::tr("Создать"),
        ]
        .iter()
        .enumerate()
        {
            tabs = tabs.child(
                tool(
                    cx,
                    ("start-page", i),
                    *name,
                    self.tab == i,
                    move |v, _, _| {
                        if let Some(d) = &mut v.session_dialog {
                            d.tab = i;
                            d.error.clear();
                        }
                    },
                )
                .h(px(40.)),
            )
        }
        let content = match self.tab {
            0 => self.list(cx),
            1 => {
                let leaf = self
                    .file
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or(crate::tr("Снимок Ardour (.ardour)").into());
                let journal = self.journal().is_some();
                let destination = self
                    .rescue
                    .out
                    .as_deref()
                    .or_else(|| v.path.as_deref().and_then(|p| startup::output(p).ok()));
                let details = match &self.rescue.done {
                    Some((_, saved, total)) => crate::i18n::message(
                        "Сохранено каналов {saved} из {total}. Проверьте длину файлов.",
                        &[format_args!("{saved}"), format_args!("{total}")],
                    ),
                    None if journal => {
                        crate::tr("Для закрытой копии сессии. Каналы сохранятся отдельно.").into()
                    }
                    _ => crate::tr("Или перетащите сюда .ardour либо журнал capture.json").into(),
                };
                stack()
                    .h(px(213.))
                    .gap_2()
                    .items_center()
                    .justify_center()
                    .bg(dialog_style::entry(BLACK))
                    .child(label(leaf, INK).truncate().max_w(px(417.)))
                    .child(tool(
                        cx,
                        "startup-choose",
                        crate::tr("Обзор файлов…"),
                        false,
                        |v, _, cx| v.pick_session(cx),
                    ))
                    .child(label(details, if journal { INK } else { MUTED }).text_size(px(12.)))
                    .when(journal, |b| {
                        b.child(
                            pack()
                                .gap_1()
                                .max_w(px(417.))
                                .child(tool(
                                    cx,
                                    "rescue-folder",
                                    crate::tr("Куда…"),
                                    false,
                                    |v, _, cx| v.pick_rescue_folder(cx),
                                ))
                                .child(
                                    label(
                                        destination
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_default(),
                                        MUTED,
                                    )
                                    .truncate()
                                    .min_w_0()
                                    .flex_1()
                                    .text_size(px(11.)),
                                ),
                        )
                    })
                    .child(
                        label(
                            crate::tr("Открывайте сохранённые сессии из доверенного источника"),
                            MUTED,
                        )
                        .text_size(px(11.)),
                    )
            }
            _ => {
                let input = field(if self.selected {
                    self.name.clone()
                } else {
                    format!("{}│", self.name)
                })
                .flex_1()
                .min_w_0()
                .justify_start()
                .px_1()
                .truncate()
                .cursor_text()
                .when(self.selected, |b| b.bg(dialog_style::selected(0x447f98)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, e: &MouseDownEvent, _, cx| {
                        if let Some(d) = &mut v.session_dialog {
                            d.selected = e.click_count == 2;
                        }
                        cx.notify()
                    }),
                );
                stack()
                    .h(px(213.))
                    .gap_2()
                    .child(
                        stack()
                            .flex_1()
                            .bg(dialog_style::entry(BLACK))
                            .child(
                                label(crate::tr("  Пустая сессия"), INK)
                                    .font_weight(FontWeight::MEDIUM)
                                    .py_1()
                                    .bg(dialog_style::selected(0x48839b)),
                            )
                            .child(
                                label(
                                    crate::tr(
                                        "  Мастер стерео   ·   48 кГц   ·   120 BPM   ·   4/4",
                                    ),
                                    MUTED,
                                )
                                .mt_2(),
                            )
                            .child(label(
                                crate::tr(
                                    "  Ctrl+Shift+N    Добавить дорожки, шины или инструменты",
                                ),
                                MUTED,
                            ))
                            .child(label(
                                crate::tr("  Ctrl+I                 Импортировать аудио или MIDI"),
                                MUTED,
                            )),
                    )
                    .child(label(crate::tr("Шкала времени     Аудио"), INK))
                    .child(label(crate::tr("Папка рабочих копий   ·   exports"), MUTED))
                    .child(
                        pack()
                            .child(label(crate::tr("Название сессии"), INK).mr_2())
                            .child(input),
                    )
            }
        };
        let notice = if !self.error.is_empty() {
            self.error.as_str()
        } else if self.journal().is_some() {
            if self.rescue.working {
                crate::tr("Извлекаю каналы в фоне. Дождитесь отчёта.")
            } else if self.rescue.done.is_some() {
                crate::tr("Проверьте report.json. Сверьте каналы с исходным дублем перед импортом.")
            } else {
                crate::tr("До извлечения закройте исходную сессию. Журнал и исходники сохранятся.")
            }
        } else if self.tab == 2 && !startup::valid_name(&self.name) {
            crate::tr("Укажите имя до 80 символов без расширения и разделителей пути")
        } else if self.tab == 2 {
            crate::tr("Откроется в отдельном окне")
        } else {
            crate::tr("Рабочая копия откроется в отдельном окне. Исходная сессия сохранится.")
        };
        let can_run = self.source().is_some() || (self.journal().is_some() && !self.rescue.working);
        let offset = v.dialog_offset(586., 286., true);
        let panel = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .child(v.dialog_title(
                cx,
                [
                    crate::tr("Недавние сессии"),
                    crate::tr("Открыть сессию"),
                    crate::tr("Новая сессия"),
                ][self.tab],
                |v| v.session_dialog = None,
            ))
            .w(px(586.))
            .gap_2()
            .p_2()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .rounded_b(px(7.))
            .shadow_lg()
            .child(
                pack()
                    .items_start()
                    .gap_2()
                    .child(tabs)
                    .child(content.flex_1().min_w_0()),
            )
            .child(
                label(
                    notice.to_string(),
                    if !self.error.is_empty() { GOLD } else { MUTED },
                )
                .truncate()
                .text_size(px(11.)),
            )
            .child(
                pack()
                    .justify_end()
                    .child(tool(
                        cx,
                        "startup-cancel",
                        if self.rescue.working {
                            crate::tr("В фон")
                        } else if self.rescue.done.is_some() {
                            crate::tr("Закрыть")
                        } else {
                            crate::tr("Отмена")
                        },
                        false,
                        |v, _, _| v.session_dialog = None,
                    ))
                    .child(
                        tool(
                            cx,
                            "startup-open",
                            self.action_label(),
                            can_run,
                            |v, _, cx| v.launch_session(cx),
                        )
                        .when(can_run, dialog_style::primary),
                    ),
            )
            .drag_over::<ExternalPaths>(|b, _, _, _| b.border_color(dialog_style::accent(GOLD)))
            .on_drop(cx.listener(|v, item: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                if let Some(d) = &mut v.session_dialog {
                    d.select_file(item.paths());
                }
                cx.notify()
            }));
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(panel)
    }
    fn select_file(&mut self, files: &[PathBuf]) {
        if self.rescue.working {
            return;
        }
        self.rescue.done = None;
        self.tab = 1;
        self.error.clear();
        self.file = None;
        if let [file] = files
            && (file.extension().is_some_and(|x| x == "ardour") || is_journal(file))
        {
            self.file = Some(file.clone())
        } else {
            self.error = crate::tr("Выберите один снимок .ardour или журнал записи").into()
        }
    }
}
impl Live {
    pub(super) fn can_startup(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.punch.is_none() && !s.snap.session.transport.exporting())
            && !self.arming
            && self.adjusting.is_none()
            && !self.closing
            && self.gesture.is_none()
    }
    pub(super) fn startup(&mut self, tab: usize, cx: &mut Context<Self>) {
        if !self.can_startup() {
            return;
        }
        let Some(out) = self
            .path
            .as_deref()
            .and_then(|p| startup::output(p).ok())
            .map(PathBuf::from)
        else {
            return;
        };
        let token = Arc::new(());
        self.reset_modal();
        self.session_dialog = Some(Dialog {
            token: token.clone(),
            tab,
            rows: Vec::new(),
            cursor: 0,
            name: "Безымянный".into(),
            selected: true,
            file: None,
            error: String::new(),
            scanning: true,
            rescue: Rescue::default(),
        });
        let scan =
            cx.background_spawn(async move { startup::recent(&out).map_err(|e| e.to_string()) });
        cx.spawn(async move |this, cx| {
            let rows = scan.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.session_dialog
                    && Arc::ptr_eq(&token, &d.token)
                {
                    d.scanning = false;
                    match rows {
                        Ok(rows) => d.rows = rows,
                        Err(e) => d.error = e,
                    }
                    cx.notify()
                }
            });
        })
        .detach();
        cx.notify()
    }
    fn pick_session(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.session_dialog else {
            return;
        };
        let token = d.token.clone();
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::tr("Выбрать снимок или журнал записи").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.session_dialog
                    && Arc::ptr_eq(&token, &d.token)
                {
                    match result {
                        Ok(Ok(Some(files))) => d.select_file(&files),
                        Ok(Ok(None)) => (),
                        _ => {
                            d.error =
                                crate::tr("Окно выбора недоступно. Перетащите снимок в диалог")
                                    .into()
                        }
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn pick_rescue_folder(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.session_dialog else {
            return;
        };
        let Some(file) = d.journal().cloned().filter(|_| !d.rescue.working) else {
            return;
        };
        let token = d.token.clone();
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(crate::tr("Сохранить каналы здесь").into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = choice.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.session_dialog
                    && Arc::ptr_eq(&token, &d.token)
                    && d.journal() == Some(&file)
                    && !d.rescue.working
                {
                    match picked {
                        Ok(Ok(Some(files))) if files.len() == 1 => {
                            d.error.clear();
                            d.rescue.out = files.into_iter().next();
                            d.rescue.done = None;
                        }
                        Ok(Ok(None)) => (),
                        _ => d.error = crate::tr("Окно выбора папки недоступно").into(),
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn launch_session(&mut self, cx: &mut Context<Self>) {
        if !self.can_startup() {
            return;
        }
        let Some(d) = &mut self.session_dialog else {
            return;
        };
        if let Some(log) = d.journal().cloned() {
            if d.rescue.working {
                return;
            }
            if let Some((file, _, _)) = &d.rescue.done {
                cx.reveal_path(file);
                return;
            }
            let Some(out) = d.rescue.out.clone().or_else(|| {
                self.path
                    .as_deref()
                    .and_then(|p| startup::output(p).ok())
                    .map(PathBuf::from)
            }) else {
                return;
            };
            d.error.clear();
            d.rescue.working = true;
            let token = d.token.clone();
            let worker = cx.background_spawn(async move {
                super::super::recovery::extract(&log, &out).map_err(|e| e.to_string())
            });
            cx.spawn(async move |this, cx| {
                let result = worker.await;
                let _ = this.update(cx, |v, cx| {
                    if let Some(d) = &mut v.session_dialog
                        && Arc::ptr_eq(&token, &d.token)
                    {
                        d.rescue.working = false;
                        match result {
                            Ok((dir, saved, total)) => {
                                d.rescue.done = Some((dir.join("report.json"), saved, total))
                            }
                            Err(message) => d.error = message,
                        }
                        cx.notify();
                    } else {
                        v.status = match result {
                            Ok((dir, saved, total)) => crate::i18n::message(
                                "Каналы {saved} из {total} · отчёт в {}",
                                &[
                                    format_args!("{saved}"),
                                    format_args!("{total}"),
                                    format_args!("{}", dir.join("report.json").display()),
                                ],
                            ),
                            Err(e) => crate::i18n::message(
                                "Ошибка извлечения · {e}",
                                &[format_args!("{e}")],
                            ),
                        };
                        cx.notify()
                    }
                });
            })
            .detach();
            cx.notify();
            return;
        }
        let Some(source) = d.source() else {
            if d.tab == 1 {
                self.pick_session(cx)
            }
            return;
        };
        let Some(out) = self.path.as_deref().and_then(|p| startup::output(p).ok()) else {
            return;
        };
        let spawn = || -> std::io::Result<std::process::Child> {
            let mut cmd = Command::new(std::env::current_exe()?);
            cmd.arg("--out")
                .arg(out)
                .arg("--latency-frames")
                .arg(self.residual.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            match source {
                Source::Existing(p) => cmd.arg("--ardour").arg(p).arg("--live"),
                Source::Empty(n) => cmd.arg("--new").arg(n),
            };
            cmd.spawn()
        };
        match spawn() {
            Err(err) => d.error = err.to_string(),
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                self.session_dialog = None;
            }
        }
        cx.notify()
    }
    pub(super) fn session_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.session_dialog.as_mut() else {
            return false;
        };
        match k.key.as_str() {
            "escape" => self.session_dialog = None,
            "return" | "enter" => self.launch_session(cx),
            "tab" => {
                d.tab = (d.tab + if k.modifiers.shift { 2 } else { 1 }) % 3;
                d.error.clear();
            }
            "up" if d.tab == 0 => d.step(-1),
            "down" if d.tab == 0 => d.step(1),
            "pageup" if d.tab == 0 => d.step(-8),
            "pagedown" if d.tab == 0 => d.step(8),
            "end" if d.tab == 0 => d.step(128),
            "home" if d.tab == 0 => d.cursor = 0,
            _ if d.tab == 2 => {
                super::version_dialog::edit_name(&mut d.name, &mut d.selected, k, cx)
            }
            _ => (),
        }
        true
    }
}
