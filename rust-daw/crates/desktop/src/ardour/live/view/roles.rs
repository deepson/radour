// SPDX-License-Identifier: GPL-3.0-or-later
//! Role and subtitle settings edit the working session. A staged path is
//! never reopened from saved metadata, and replacement requires Apply.
use super::super::cues::{self, Change, Settings};
use super::*;
use std::path::PathBuf;

// A truncated regex can still compile and select a different speaker.
// Reject the whole insertion before clearing or extending the draft.
fn insert_field(
    field: &mut String,
    text: &str,
    replace: bool,
    limit: usize,
) -> Result<(), &'static str> {
    let used = if replace { 0 } else { field.len() };
    if text.len() > limit.saturating_sub(used) {
        return Err(crate::tr("Слишком длинное значение"));
    }
    if text.chars().any(char::is_control) {
        return Err(crate::tr("Введите одну строку без служебных символов"));
    }
    if replace {
        field.clear();
    }
    field.push_str(text);
    Ok(())
}

#[derive(Default)]
pub(super) struct Roles {
    track: String,
    route: String,
    name: String,
    token: Arc<()>,
    version: u64,
    draft: Settings,
    fields: [String; 3],
    focus: Option<usize>,
    replace: bool,
    file: Option<PathBuf>,
    notice: String,
    actors: Vec<(String, usize)>,
    total: usize,
}
impl Roles {
    fn new(s: &State, selected: &str) -> Self {
        let mut d = Self {
            version: s.snap.session.cue_version,
            ..Default::default()
        };
        let mut target = selected;
        let has_selection = s
            .snap
            .session
            .tracks
            .iter()
            .any(|t| t.audio && t.id == selected);
        if let Some(ref sheet) = s.cues {
            if !has_selection && !sheet.scope.is_empty() {
                target = &sheet.scope;
            }
            d.total = sheet.rows.len();
            d.actors = sheet.popular_actors().to_vec();
        }
        if let Some(t) = s
            .snap
            .session
            .tracks
            .iter()
            .find(|t| t.audio && t.id == target)
        {
            d.route = t.id.clone();
            d.name = t.name.clone();
        }
        d.reset(s, s.cues.as_ref().is_some_and(|c| !c.scope.is_empty()));
        d
    }
    fn reset(&mut self, s: &State, lane: bool) {
        self.track = if lane {
            self.route.clone()
        } else {
            String::new()
        };
        self.draft = s
            .cues
            .as_ref()
            .map(|c| c.policy(&self.track))
            .unwrap_or_default();
        self.fields = [
            self.draft.pattern.clone(),
            self.draft.lead.to_string(),
            self.draft.offset.to_string(),
        ];
        self.focus = None;
        self.notice.clear();
        self.file = None;
    }
    fn stage(&mut self, files: &[PathBuf]) {
        self.focus = None;
        if let [file] = files
            && file
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(cues::allowed)
        {
            self.file = Some(file.clone());
            self.notice.clear();
        } else {
            self.file = None;
            self.notice = crate::tr("Выберите один файл .ass, .ssa или .srt").into()
        }
    }
    fn parsed(&self) -> Result<Change, String> {
        if let Some(file) = &self.file {
            return Ok(Change::Import(file.clone()));
        }
        if self.total == 0 {
            return Err(crate::tr("Сначала выберите файл субтитров").into());
        }
        let mut opt = self.draft.clone();
        opt.pattern = self.fields[0].clone();
        opt.lead = self.fields[1]
            .parse()
            .map_err(|_| crate::tr("Отступ от 0 до 30 000 мс"))?;
        opt.offset = self.fields[2]
            .parse()
            .map_err(|_| crate::tr("Смещение от −86 400 000 до 86 400 000 мс"))?;
        opt.check()?;
        Ok(Change::Configure(self.track.clone(), opt))
    }
    pub(super) fn status(&self) -> Value {
        json!({"track":self.track,"actor":self.fields[0],"lead":self.fields[1],"offset":self.fields[2],
        "auto":self.draft.auto,"visible":self.draft.visible,"focus":self.focus,"staged":self.file.is_some(),"notice":self.notice})
    }
}
impl Live {
    pub(super) fn prepare_roles(&mut self) {
        self.roles = self
            .state
            .as_ref()
            .map(|s| Roles::new(s, &self.selected))
            .unwrap_or_default();
    }
    pub(super) fn stage_subtitles(&mut self, files: &[PathBuf]) {
        if self.preferences != Some(6) {
            self.show_preferences(6);
        }
        self.roles.stage(files);
    }
    fn apply_roles(&mut self) {
        if !self.can_import()
            || self
                .state
                .as_ref()
                .is_none_or(|s| s.pending_fader.is_some())
        {
            self.roles.notice = crate::tr("Остановите транспорт и завершите проход фейдера").into();
            return;
        }
        if self.state.as_ref().is_some_and(|s| s.film.is_some()) {
            self.roles.notice = crate::tr("Реплики связаны с видеомонтажом").into();
            return;
        }
        if self
            .state
            .as_ref()
            .is_some_and(|s| s.snap.session.cue_version != self.roles.version)
        {
            self.roles.notice = crate::tr("Реплики изменились. Откройте настройки заново").into();
            return;
        }
        match self.roles.parsed() {
            Err(e) => self.roles.notice = e,
            Ok(cmd) => {
                self.preferences = None;
                self.change(|p| p.timing.set("dialogue", true));
                self.send(Action::Subtitles(cmd));
            }
        }
    }
    fn pick_subtitles(&mut self, cx: &mut Context<Self>) {
        let token = self.roles.token.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::tr("Выбрать субтитры").into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = picker.await;
            let _ = this.update(cx, |v, cx| {
                if v.preferences == Some(6) && Arc::ptr_eq(&v.roles.token, &token) {
                    match paths {
                        Ok(Ok(Some(files))) => v.roles.stage(&files),
                        Ok(Ok(None)) => (),
                        _ => {
                            v.roles.notice =
                                crate::tr("Перетащите файл из файлового менеджера").into()
                        }
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }
    pub(super) fn role_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        if matches!(k.key.as_str(), "enter" | "return") {
            self.apply_roles();
            return true;
        }
        let d = &mut self.roles;
        let Some(i) = d.focus else { return false };
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let field = &mut d.fields[i];
        match k.key.as_str() {
            "escape" => d.focus = None,
            "tab" => {
                d.focus = Some((i + if k.modifiers.shift { 2 } else { 1 }) % 3);
                d.replace = true;
            }
            "a" | "ф" if ctrl => d.replace = true,
            "backspace" | "delete" => {
                if d.replace {
                    field.clear()
                } else {
                    field.pop();
                }
                d.replace = false;
            }
            key => {
                let text = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else if key == "space" {
                    Some(" ".to_string())
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.into()))
                };
                if let Some(text) = text {
                    let limit = if i == 0 { daw_cues::MAX_PATTERN } else { 10 };
                    if let Err(message) = insert_field(field, &text, d.replace, limit) {
                        d.notice = message.into();
                        return true;
                    }
                    d.replace = false;
                }
            }
        }
        d.notice.clear();
        true
    }
    pub(super) fn role_panel(&self, cx: &Context<Self>, content: Stateful<Div>) -> Stateful<Div> {
        let d = &self.roles;
        let mut panel = content
            .gap(px(5.))
            .drag_over::<ExternalPaths>(|el, _, _, _| el.bg(rgb(0x405e4b)))
            .on_drop(cx.listener(|v, files: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                v.roles.stage(files.paths());
                cx.notify();
            }))
            .child(
                pack()
                    .h(px(34.))
                    .flex_none()
                    .child(
                        tool(
                            cx,
                            "choose-subs",
                            crate::tr("Выбрать ASS / SRT…"),
                            false,
                            |v, _, cx| v.pick_subtitles(cx),
                        )
                        .h(px(26.)),
                    )
                    .child(
                        label(
                            crate::i18n::message(
                                "  Реплик в проекте  ·  {}",
                                &[format_args!("{}", d.total)],
                            ),
                            MUTED,
                        )
                        .flex_1()
                        .truncate(),
                    ),
            );
        if let Some(path) = &d.file {
            panel = panel
                .child(
                    label(
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                        GOLD,
                    )
                    .truncate(),
                )
                .child(label(
                    if d.total == 0 {
                        crate::tr("Текст будет встроен в рабочую сессию.")
                    } else {
                        crate::tr("Заменит текст и правила всех ролей. Ctrl+Z вернёт прежние.")
                    },
                    INK,
                ))
                .child(
                    tool(
                        cx,
                        "cancel-staged",
                        crate::tr("Отменить выбор файла"),
                        false,
                        |v, _, _| v.roles.file = None,
                    )
                    .w(px(196.)),
                );
        } else if d.total == 0 {
            panel = panel.child(label(
                crate::tr("Перетащите файл в это окно или на таймлайн."),
                INK,
            ));
        } else {
            let mut scopes = pack().flex_none().h(px(31.)).child(
                tool(
                    cx,
                    "cue-prj",
                    crate::tr("Весь проект"),
                    d.track.is_empty(),
                    |v, _, _| {
                        if let Some(s) = v.state.as_ref() {
                            v.roles.reset(s, false)
                        }
                    },
                )
                .h(px(25.)),
            );
            if !d.route.is_empty() {
                scopes = scopes.child(
                    tool(
                        cx,
                        "cue-lane",
                        crate::i18n::message("Дорожка  ·  {}", &[format_args!("{}", d.name)]),
                        !d.track.is_empty(),
                        |v, _, _| {
                            if let Some(s) = v.state.as_ref() {
                                v.roles.reset(s, true)
                            }
                        },
                    )
                    .max_w(px(280.))
                    .truncate()
                    .h(px(25.)),
                );
            }
            panel = panel.child(scopes);
            if !d.actors.is_empty() {
                let mut actors = pack()
                    .flex_none()
                    .h(px(27.))
                    .child(label(crate::tr("Роли  "), MUTED));
                for (i, (actor, n)) in d.actors.iter().enumerate() {
                    let pattern = daw_cues::actor_pattern(actor);
                    actors = actors.child(
                        tool(
                            cx,
                            ("role", i),
                            format!("{actor} · {n}"),
                            pattern == d.fields[0],
                            move |v, _, _| {
                                let d = &mut v.roles;
                                d.fields[0] = pattern.clone();
                                d.focus = None;
                                d.notice.clear();
                                d.draft.auto = false;
                            },
                        )
                        .max_w(px(128.))
                        .min_w_0()
                        .truncate(),
                    )
                }
                panel = panel.child(actors.child(tool(
                    cx,
                    "cue-all",
                    crate::tr("Все"),
                    false,
                    |v, _, _| {
                        v.roles.fields[0].clear();
                        v.roles.draft.auto = false;
                        v.roles.notice.clear();
                        v.roles.focus = None
                    },
                )));
            }
            for (i, title) in [
                crate::tr("Имя роли, regex"),
                crate::tr("До реплики, мс"),
                crate::tr("Сдвиг, мс"),
            ]
            .iter()
            .enumerate()
            {
                let editing = d.focus == Some(i);
                let text = if editing && !d.replace {
                    format!("{}│", d.fields[i])
                } else if d.fields[i].is_empty() {
                    crate::tr("Без фильтра").to_owned()
                } else {
                    d.fields[i].clone()
                };
                panel = panel.child(
                    pack()
                        .flex_none()
                        .h(px(30.))
                        .child(label(*title, INK).w(px(170.)).flex_none())
                        .child(
                            label(text, if editing { GOLD } else { INK })
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .px_1()
                                .bg(if editing && d.replace {
                                    dialog_style::selected(0x215273)
                                } else {
                                    dialog_style::entry(0x18191a)
                                })
                                .border_1()
                                .border_color(if editing {
                                    dialog_style::accent(GOLD)
                                } else {
                                    dialog_style::edge(BLACK)
                                })
                                .cursor_text()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| {
                                        v.roles.replace = v.roles.focus != Some(i);
                                        v.roles.focus = Some(i);
                                        cx.notify()
                                    }),
                                ),
                        ),
                );
            }
            panel = panel.child(
                pack()
                    .h(px(28.))
                    .flex_none()
                    .child(
                        tool(
                            cx,
                            "cue-auto",
                            crate::tr("По имени дорожки"),
                            d.draft.auto && d.fields[0].is_empty(),
                            |v, _, _| {
                                let d = &mut v.roles;
                                d.draft.auto = !d.draft.auto || !d.fields[0].is_empty();
                                d.fields[0].clear();
                                d.focus = None;
                                d.notice.clear()
                            },
                        )
                        .h(px(24.)),
                    )
                    .child(
                        tool(
                            cx,
                            "cue-visible",
                            crate::tr("Показывать на линейке"),
                            d.draft.visible,
                            |v, _, _| {
                                v.roles.draft.visible = !v.roles.draft.visible;
                                v.roles.focus = None;
                            },
                        )
                        .h(px(24.)),
                    ),
            );
            panel=panel.child(label(crate::tr("При отсутствии совпадения имени видны все роли. Сдвиг может быть отрицательным."),MUTED).text_size(px(11.)).flex_none());
        }
        let warn = if d.notice.is_empty() {
            crate::tr("Для замены текста перетащите файл сюда.")
        } else {
            &d.notice
        };
        panel
            .child(
                label(
                    warn.to_owned(),
                    if d.notice.is_empty() { MUTED } else { GOLD },
                )
                .flex_none()
                .text_size(px(12.)),
            )
            .child(
                pack().h(px(30.)).flex_none().child(
                    tool(
                        cx,
                        "cue-apply",
                        if d.file.is_some() {
                            if d.total > 0 {
                                crate::tr("Заменить субтитры")
                            } else {
                                crate::tr("Импортировать субтитры")
                            }
                        } else {
                            crate::tr("Применить к сессии")
                        },
                        true,
                        |v, _, _| v.apply_roles(),
                    )
                    .h(px(26.))
                    .px_3(),
                ),
            )
    }
}

#[cfg(test)]
mod role_input_tests {
    use super::insert_field;
    use daw_cues::MAX_PATTERN;

    #[test]
    fn paste_never_applies_a_different_valid_pattern_or_partial_offset() {
        let mut pattern = "^Б$".to_string();
        let mut long = "(?x)^Ян$".to_string();
        long.push_str(&" ".repeat(MAX_PATTERN - long.len()));
        // Cutting just before the alternative would leave a valid pattern.
        long.push_str("|^Ёж$");
        for bad in [long.as_str(), "^Я\nн$"] {
            assert!(insert_field(&mut pattern, bad, true, MAX_PATTERN).is_err());
            assert_eq!(pattern, "^Б$");
        }
        let exact = "Ё".repeat(MAX_PATTERN / 2);
        insert_field(&mut pattern, &exact, true, MAX_PATTERN).unwrap();
        assert!(insert_field(&mut pattern, "я", false, MAX_PATTERN).is_err());
        assert_eq!(pattern, exact);

        let mut offset = "-250".to_string();
        assert!(insert_field(&mut offset, "00000000001", true, 10).is_err());
        assert_eq!(offset, "-250");
        insert_field(&mut offset, "0", false, 10).unwrap();
        assert_eq!(offset, "-2500");
    }
}
