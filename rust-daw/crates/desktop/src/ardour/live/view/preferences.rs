// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-02. Local view preferences, shared with workspace commands and history.
use super::*;
const TABS: [&str; 10] = [
    "Редактор",
    "Волны",
    "Панели",
    "Клавиши",
    "О сборке",
    "Плагины",
    "Реплики",
    "Замер",
    "Оформление",
    "Язык",
];

impl Live {
    pub(super) fn show_preferences(&mut self, tab: usize) {
        self.dismiss_menu();
        self.floating = None;
        self.meter_watch.picker = None;
        if self.preferences.is_none() {
            self.reset_modal();
        }
        self.preferences = Some(tab);
        if tab == 6 {
            self.prepare_roles()
        }
        self.key_editor = Default::default();
    }
    pub(super) fn preferences_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let shortcut =
            key.modifiers.control && key.modifiers.alt && matches!(key.key.as_str(), "p" | "з");
        if let Some(i) = self.preferences {
            if i == 7 && self.meter_pref_key(key) {
                return true;
            }
            if i == 6 && self.role_key(key, cx) {
                return true;
            }
            if i == 3 && self.binding_key(key) {
                return true;
            }
            match key.key.as_str() {
                "escape" | "enter" => self.preferences = None,
                "left" | "up" => self.show_preferences((i + TABS.len() - 1) % TABS.len()),
                "right" | "down" | "tab" => self.show_preferences((i + 1) % TABS.len()),
                _ if shortcut => self.preferences = None,
                _ => (),
            }
            return true;
        }
        if shortcut
            && self.gesture.is_none()
            && self.channels.is_none()
            && self.duplicate.is_none()
            && self.removing.is_none()
            && self.export_dialog.is_none()
            && self.numeric.is_none()
        {
            self.show_preferences(0);
            return true;
        }
        false
    }
    pub(super) fn preferences_view(&self, tab: usize, cx: &Context<Self>) -> Div {
        let p = self.views.current;
        let c = self.colors();
        let styling = self.cinema();
        let fg = if styling { c.text } else { INK };
        let secondary = if styling { c.sub } else { MUTED };
        let width =
            (self.dimensions.0 - 40.).clamp(410., if matches!(tab, 3 | 6) { 816. } else { 640. });
        let height = (self.dimensions.1 - 40.).clamp(
            265.,
            if matches!(tab, 3 | 6 | 8 | 9) {
                540.
            } else {
                412.
            },
        );
        let mut nav = stack()
            .id("prefs-nav")
            .overflow_y_scroll()
            .w(px(144.))
            .flex_none()
            .gap_1()
            .bg(rgb(if styling { c.panel } else { 0x1d1e20 }))
            .p_1();
        for (i, title) in TABS.iter().enumerate() {
            nav = nav.child(
                self.panel_tool(
                    cx,
                    ("preferences-tab", i),
                    if i == 9 {
                        format!("{} / EN", crate::tr(title))
                    } else {
                        crate::tr(title).to_owned()
                    },
                    tab == i,
                    move |v, _, _| v.show_preferences(i),
                )
                .w_full()
                .h(px(28.)),
            );
        }
        let mut content = stack()
            .id(("prefs-list", tab))
            .flex_1()
            .overflow_y_scroll()
            .px_3()
            .py_1()
            .gap(px(2.));
        let check = |title: &'static str, active: bool, action: fn(&mut Layout)| {
            pack()
                .h(px(29.))
                .flex_none()
                .cursor_pointer()
                .hover(move |d| d.bg(rgb(if styling { c.button } else { 0x494b4e })))
                .child(
                    field(if active { "✓" } else { "" })
                        .w(px(20.))
                        .text_color(dialog_style::mint(GREEN))
                        .when(styling, |b| {
                            b.bg(rgb(c.button))
                                .border_color(rgb(c.edge))
                                .text_color(rgb(c.accent))
                        }),
                )
                .child(label(title, fg).pl_1().truncate())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.change(action);
                        cx.notify()
                    }),
                )
        };
        let info = |title: &str, value: &str| {
            pack()
                .h(px(27.))
                .flex_none()
                .child(label(title.to_owned(), INK).flex_1().truncate())
                .child(label(value.to_owned(), GOLD))
        };
        match tab {
            0 => {
                content = content
                    .child(
                        pack()
                            .h(px(32.))
                            .flex_none()
                            .child(label(crate::tr("Слежение за головкой"), INK).flex_1())
                            .child(self.panel_tool(
                                cx,
                                "prefs-follow",
                                p.follow.label(),
                                false,
                                |v, _, _| v.change(|p| p.follow = p.follow.next()),
                            )),
                    )
                    .child(check(
                        crate::tr("Сократить анимацию"),
                        p.reduced,
                        |p| p.reduced = !p.reduced,
                    ))
                    .child(check(
                        crate::tr("Точка правки на головке"),
                        p.edit_at_head,
                        |p| p.edit_at_head = !p.edit_at_head,
                    ))
                    .child(check(
                        crate::tr("Прилипание к сетке"),
                        p.timing.snap,
                        |p| p.timing.snap = !p.timing.snap,
                    ))
                    .child(check(
                        crate::tr("Границы выделения на линейке"),
                        !p.hide_tips,
                        |p| p.hide_tips = !p.hide_tips,
                    ))
                    .child(check(
                        crate::tr("Высоты дорожек из сессии"),
                        p.timing.heights,
                        |p| p.timing.heights = !p.timing.heights,
                    ))
                    .child(check(
                        crate::tr("Показывать автоматизацию при касании"),
                        p.follow_knob,
                        |p| p.follow_knob = !p.follow_knob,
                    ))
                    .child(check(
                        crate::tr("Оставлять полосу открытой после правки точек"),
                        p.pin_edited,
                        |p| p.pin_edited = !p.pin_edited,
                    ))
                    .child(check(
                        crate::tr("Прежние клавиши Radour"),
                        p.lab_keys,
                        |p| p.lab_keys = !p.lab_keys,
                    ));
            }
            1 => {
                content = content
                    .child(check(
                        crate::tr("Учитывать фейды и огибающие"),
                        !p.raw_wave,
                        |p| p.raw_wave = !p.raw_wave,
                    ))
                    .child(check(
                        crate::tr("Логарифмический масштаб"),
                        p.log_wave,
                        |p| p.log_wave = !p.log_wave,
                    ))
                    .child(check(
                        crate::tr("Среднеквадратический уровень (RMS)"),
                        p.rms,
                        |p| p.rms = !p.rms,
                    ))
                    .child(check(
                        crate::tr("Волна по модулю"),
                        p.rectified,
                        |p| p.rectified = !p.rectified,
                    ))
                    .child(check(
                        crate::tr("Нулевая линия"),
                        !p.hide_zero,
                        |p| p.hide_zero = !p.hide_zero,
                    ))
                    .child(check(
                        crate::tr("Показывать обработку области (Region FX)"),
                        !p.hide_fx_waves,
                        |p| p.hide_fx_waves = !p.hide_fx_waves,
                    ))
                    .child(
                        label(
                            if p.raw_wave {
                                crate::tr("Сначала включите фейды и огибающие для Region FX.")
                            } else {
                                crate::tr("Region FX · до 30 с на область, после остановки.")
                            },
                            MUTED,
                        )
                        .mt_3(),
                    );
            }
            2 => {
                content = content
                    .child(check(
                        crate::tr("Панель правки области"),
                        p.clip_tools,
                        |p| p.clip_tools = !p.clip_tools,
                    ))
                    .child(check(
                        crate::tr("Панель реплик и отступа"),
                        p.cue_tools,
                        |p| {
                            p.cue_tools = !p.cue_tools;
                            if p.cue_tools {
                                p.timing.dialogue = true
                            }
                        },
                    ))
                    .child(check(
                        crate::tr("Реплики на линейке и дорожках"),
                        p.timing.dialogue,
                        |p| {
                            p.timing.dialogue = !p.timing.dialogue;
                            if !p.timing.dialogue {
                                p.cue_tools = false
                            }
                        },
                    ))
                    .child(check(
                        crate::tr("Полоса микшера слева"),
                        p.strip,
                        |p| p.strip = !p.strip,
                    ))
                    .child(check(
                        crate::tr("Мастер в редакторе"),
                        p.timing.master,
                        |p| p.timing.master = !p.timing.master,
                    ))
                    .child(check(crate::tr("Видеолинейка"), p.ruler, |p| {
                        p.ruler = !p.ruler
                    }))
                    .child(check(
                        crate::tr("Списки редактора"),
                        p.regions,
                        |p| p.regions = !p.regions,
                    ))
                    .child(check(
                        crate::tr("Список микшера"),
                        p.routes,
                        |p| p.routes = !p.routes,
                    ))
                    .child(check(
                        crate::tr("Микшер сверху в совмещённом виде"),
                        p.mixer_top,
                        |p| p.mixer_top = !p.mixer_top,
                    ));
            }
            9 => {
                let langs: Vec<_> = crate::i18n::options().collect();
                content = content.child(
                    label(
                        format!("{} · {}", crate::tr("Язык интерфейса"), crate::i18n::code()),
                        fg,
                    )
                    .my_1(),
                );
                for pair in langs.chunks(2) {
                    let mut row = pack().w_full().h(px(31.)).flex_none().gap_1();
                    for &(id, name, active) in pair {
                        row = row.child(
                            self.panel_tool(
                                cx,
                                ("ui-language", id),
                                if active {
                                    format!("✓ {name}")
                                } else {
                                    name.to_string()
                                },
                                active,
                                move |v, _, cx| {
                                    match crate::i18n::select(id) {
                                        Ok(()) => {
                                            v.language_error = false;
                                            v.status = crate::tr("Настройка сохранена").to_owned();
                                            cx.refresh_windows();
                                        }
                                        Err(_) => v.language_error = true,
                                    }
                                    cx.notify();
                                },
                            )
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .truncate(),
                        );
                    }
                    content = content.child(row);
                }
                if self.language_error {
                    content =
                        content.child(label(crate::tr("Не удалось сохранить выбор языка"), RED));
                }
            }
            8 => {
                let mut swatches = pack().mt_1().gap(px(7.)).h(px(64.));
                for (i, (theme, title)) in cinema::Theme::ALL.into_iter().enumerate() {
                    let c = theme.palette();
                    let title = crate::tr(title);
                    swatches = swatches.child(
                        stack()
                            .id(("theme", i))
                            .flex_1()
                            .h_full()
                            .bg(rgb(c.base))
                            .rounded(px(7.))
                            .border_2()
                            .border_color(rgb(if theme == p.theme { c.accent } else { 0x191a1d }))
                            .cursor_pointer()
                            .hover(move |b| b.border_color(rgb(c.accent)))
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .child(
                                pack()
                                    .children([c.accent, c.needle, c.tracks[1], c.tracks[2]].map(
                                        |ink| div().size(px(11.)).bg(rgb(ink)).rounded_full(),
                                    )),
                            )
                            .child(label(
                                format!("{}{title}", if theme == p.theme { "✓ " } else { "" }),
                                c.text,
                            ))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.change(|p| p.theme = theme);
                                cx.notify()
                            })),
                    );
                }
                content = content
                    .child(label(crate::tr("Цветовая схема"), fg).mt_1())
                    .child(swatches);
                let t = p.tabs;
                content = content
                    .child(label(crate::tr("Вкладки в шапке"), fg).mt_2())
                    .child(check(crate::tr("Редактор"), t.editor, |p| {
                        p.tabs.editor = !p.tabs.editor
                    }))
                    .child(check(crate::tr("Микшер"), t.mixer, |p| {
                        p.tabs.mixer = !p.tabs.mixer
                    }))
                    .child(check(crate::tr("Рекордер"), t.recorder, |p| {
                        p.tabs.recorder = !p.tabs.recorder
                    }))
                    .child(check(crate::tr("Очередь"), t.cues, |p| {
                        p.tabs.cues = !p.tabs.cues
                    }))
                    .child(check(crate::tr("Пианоролл"), t.piano, |p| {
                        p.tabs.piano = !p.tabs.piano
                    }))
                    .child(label(
                        crate::tr("Все разделы доступны в меню «Окна»."),
                        secondary,
                    ))
                    .child(
                        check(
                            crate::tr("Классическая шапка с полным меню"),
                            t.classic,
                            |p| p.tabs.classic = !p.tabs.classic,
                        )
                        .mt_2(),
                    )
                    .child(
                        self.panel_tool(
                            cx,
                            "cinema-layout",
                            crate::tr("Кино  ·  монитор справа, цепочка снизу"),
                            false,
                            |v, _, _| v.change(Layout::cinema_layout),
                        )
                        .h(px(30.))
                        .mt_2(),
                    );
            }
            7 => content = self.meter_pref_panel(cx, content),
            5 => content = self.editor_options(cx, content),
            6 => content = self.role_panel(cx, content),
            3 => content = self.key_page(cx, content),
            _ => {
                content = content
                    .child(
                        label(format!("Radour {}", crate::VERSION.trim()), GREEN)
                            .text_size(px(21.))
                            .mt_2(),
                    )
                    .child(label(crate::tr("Независимый форк Ardour"), INK))
                    .child(info(crate::tr("Основа"), "Ardour 9.8"))
                    .child(info(crate::tr("Интерфейс"), "Rust + GPUI"))
                    .child(info(crate::tr("Движок"), "libardour"))
                    .child(info(crate::tr("Лицензия"), "GNU GPL v3"))
                    .child(
                        label(
                            crate::tr("Спасибо разработчикам Ardour и участникам проекта."),
                            MUTED,
                        )
                        .mt_2(),
                    );
                let rows = self.frames.labels();
                if !rows.is_empty() {
                    content = content.child(
                        label(
                            crate::tr("Подготовка кадра и интервал GPUI, мс · медиана / 95%"),
                            MUTED,
                        )
                        .mt_2(),
                    );
                    for (title, value) in rows {
                        content = content.child(info(title, &value));
                    }
                }
            }
        }
        let offset = self.dialog_offset(width, height, false);
        let panel = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .w(px(width))
            .h(px(height))
            .bg(rgb(if styling { c.raised } else { 0x323336 }))
            .when(styling, |b| b.rounded(px(9.)).overflow_hidden())
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .shadow_lg()
            .child(
                pack()
                    .h(px(35.))
                    .px_2()
                    .bg(rgb(if styling { c.panel } else { 0x242527 }))
                    .flex_none()
                    .child(self.dialog_caption(
                        cx,
                        if tab >= 3 {
                            crate::tr(TABS[tab])
                        } else {
                            crate::tr("Параметры")
                        },
                    ))
                    .child(self.dialog_close(cx, |v| v.preferences = None)),
            )
            .child(div().flex().flex_1().min_h_0().child(nav).child(content))
            .child(
                pack()
                    .h(px(38.))
                    .px_2()
                    .flex_none()
                    .child(
                        label(
                            if tab == 6 {
                                crate::tr("Ctrl+Z для отмены после применения")
                            } else if self.block_save {
                                crate::tr("Вид не сохранён. Ctrl+0 для сброса")
                            } else {
                                crate::tr("Изменения вида сохраняются сразу")
                            },
                            secondary,
                        )
                        .flex_1()
                        .truncate(),
                    )
                    .child(self.panel_tool(
                        cx,
                        "prefs-close",
                        crate::tr("Закрыть"),
                        false,
                        |v, _, _| v.preferences = None,
                    )),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(panel)
            .when(tab == 7 && self.meter_watch.picker.is_some(), |b| {
                b.child(self.meter_dropdown(cx))
            })
    }
}
