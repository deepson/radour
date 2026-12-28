// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-01. The manager describes this engine's catalog only. Visibility,
//! favorite and preferred UI are independent of session DSP and discovery.
use super::editor_policy::Mode;
use super::*;
use daw_control::engine::Effect;
use std::collections::BTreeMap;

const FILTERS: [(&str, &str); 7] = [
    ("all", "Все"),
    ("favorites", "Избранные"),
    ("hidden", "Скрытые"),
    ("used", "В каналах"),
    ("native", "Своё окно"),
    ("generic", "Только регуляторы"),
    ("sidechain", "Боковая цепь"),
];
#[derive(Default)]
pub(super) struct Manager {
    query: String,
    replace: bool,
    filter: usize,
    index: usize,
    scroll: ScrollHandle,
    sort: usize,
    reverse: bool,
}
fn native(e: &Effect) -> bool {
    native_ui::available() && (e.format.starts_with("Windows ") || native_ui::has_module(&e.uri))
}
fn flag(p: &Layout, k: u16, hide: bool) -> bool {
    if hide { p.hidden(k) } else { p.favorite(k) }
}
type Uses<'a> = BTreeMap<&'a str, Vec<&'a str>>;
fn uses(s: &State) -> Uses<'_> {
    let mut map = Uses::new();
    for r in &s.music.console {
        for slot in &r.slots {
            if !slot.uri.is_empty() {
                map.entry(&slot.uri).or_default().push(&r.name);
            }
        }
    }
    map
}
fn count(map: &Uses<'_>, e: &Effect) -> usize {
    map.get(e.uri.as_str()).map_or(0, Vec::len)
}
impl Manager {
    fn accepts(&self, p: &Layout, map: &Uses<'_>, e: &Effect) -> bool {
        let mode = match self.filter {
            1 => p.favorite(e.key),
            2 => p.hidden(e.key),
            3 => count(map, e) > 0,
            4 => native(e),
            5 => !native(e),
            6 => patchbay::sidechain(e),
            _ => true,
        };
        mode && patchbay::accepts(e, &self.query)
    }
    fn rows<'a>(&self, s: &'a State, p: &Layout, map: &Uses<'_>) -> Vec<&'a Effect> {
        let mut rows: Vec<_> = s
            .music
            .effects
            .iter()
            .filter(|e| self.accepts(p, map, e))
            .collect();
        match self.sort {
            1 => rows.sort_by_key(|e| !p.favorite(e.key)),
            2 => rows.sort_by_key(|e| !p.hidden(e.key)),
            3 => rows.sort_by_key(|e| e.name.to_lowercase()),
            4 => rows.sort_by_key(|e| e.maker.to_lowercase()),
            5 => rows.sort_by_key(|e| (e.inputs, e.outputs)),
            6 => rows.sort_by_key(|e| !native(e)),
            7 => rows.sort_by_key(|e| std::cmp::Reverse(count(map, e))),
            8 => rows.sort_by_key(|e| &e.category),
            _ => rows.sort_by_key(|e| &e.format),
        }
        if self.reverse {
            rows.reverse();
        }
        rows
    }
    fn focus(&mut self, n: usize) {
        self.index = n;
        self.scroll.scroll_to_item(n);
    }
    fn set_filter(&mut self, i: usize) {
        self.filter = i;
        self.focus(0);
    }
    pub(super) fn status(&self, s: &State, p: &Layout) -> Value {
        let usage = uses(s);
        let rows = self.rows(s, p, &usage);
        let idx = self.index.min(rows.len().saturating_sub(1));
        json!({"query":self.query,"filter":FILTERS[self.filter].0,"index":idx,"uri":rows.get(idx).map(|e|&e.uri),
             "count":rows.len(),"sort":self.sort,"reverse":self.reverse,
             "results":rows.iter().map(|e|json!({"uri":e.uri,"native":native(e),"uses":count(&usage,e),"category":e.category,"format":e.format})).collect::<Vec<_>>()})
    }
}
impl Live {
    pub(super) fn show_manager(&mut self) {
        self.dismiss_menu();
        self.preferences = None;
        self.floating = None;
        self.reset_modal();
        self.manager = Some(Manager::default());
    }
    pub(super) fn configure_manager(&mut self, a: &Value) -> Result<(), String> {
        if !a["enabled"].as_bool().ok_or(crate::tr("Состояние"))? {
            self.manager = None;
            return Ok(());
        }
        if self.chain_queue.is_some()
            || self.gesture.is_some()
            || self.export_dialog.is_some()
            || self.channels.is_some()
            || self.session_dialog.is_some()
            || self.settings.is_some()
            || self.import_dialog.is_some()
            || self.duplicate.is_some()
            || self.removing.is_some()
            || self.review_panel.is_some()
            || self.cue_text.is_some()
            || self.version_dialog.is_some()
            || self.numeric.is_some()
            || self.floating.is_some()
            || self.preferences.is_some()
        {
            return Err(crate::tr("Сначала завершите действие или закройте диалог").into());
        }
        let filter = FILTERS
            .iter()
            .position(|(id, _)| a["filter"] == *id)
            .ok_or(crate::tr("Фильтр плагинов"))?;
        let query = a["query"]
            .as_str()
            .filter(|q| q.chars().count() <= 96 && !q.chars().any(char::is_control))
            .ok_or(crate::tr("Поиск по плагинам"))?
            .to_owned();
        self.dismiss_menu();
        self.reset_modal();
        self.manager = Some(Manager {
            query,
            filter,
            ..Default::default()
        });
        Ok(())
    }
    fn plugin_flag(&mut self, k: u16, hide: bool) {
        self.change(|p| p.set_plugin_flag(k, hide, !flag(p, k, hide)));
    }
    pub(super) fn manager_key(&mut self, k: &Keystroke) -> bool {
        let Some(m) = &mut self.manager else {
            return false;
        };
        let key = k.key.as_str();
        if key == "escape" {
            self.manager = None;
            return true;
        }
        if k.modifiers.control && matches!(key, "z" | "я") {
            let _ = self.workspace("workspace.history", json!({"redo":k.modifiers.shift}));
            return true;
        }
        if k.modifiers.control && matches!(key, "f" | "а" | "a" | "ф") {
            m.replace = true;
            return true;
        }
        let Some(s) = self.state.as_ref() else {
            return true;
        };
        let rows = m.rows(s, &self.views.current, &uses(s));
        let end = rows.len().saturating_sub(1);
        let index = m.index.min(end);
        match key {
            "home" => m.focus(0),
            "end" => m.focus(end),
            "up" => m.focus(index.saturating_sub(1)),
            "down" => m.focus((index + 1).min(end)),
            "pageup" => m.focus(index.saturating_sub(10)),
            "pagedown" => m.focus((index + 10).min(end)),
            "tab" => m.set_filter(
                (m.filter
                    + if k.modifiers.shift {
                        FILTERS.len() - 1
                    } else {
                        1
                    })
                    % FILTERS.len(),
            ),
            "enter" | "return" | "delete" => {
                if let Some(row) = rows.get(index) {
                    self.plugin_flag(row.key, key == "delete");
                }
            }
            "backspace" => {
                if m.replace || k.modifiers.control {
                    m.query.clear();
                } else {
                    m.query.pop();
                }
                m.replace = false;
                m.focus(0);
            }
            _ if !k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform => {
                let ch = if key == "space" {
                    " "
                } else {
                    k.key_char.as_deref().unwrap_or(key)
                };
                if ch.chars().count() == 1 && !ch.chars().any(char::is_control) {
                    if m.replace {
                        m.query.clear();
                        m.replace = false;
                    }
                    if m.query.chars().count() < 96 {
                        m.query.push_str(ch);
                        m.focus(0);
                    }
                }
            }
            _ => (),
        }
        true
    }
}
impl Manager {
    fn choice(&self, cx: &Context<Live>, key: u16, hide: bool, on: bool) -> Stateful<Div> {
        tool(
            cx,
            ("mgr-flag", key as usize * 2 + usize::from(hide)),
            if on {
                if hide { "●" } else { "★" }
            } else if hide {
                "○"
            } else {
                "☆"
            },
            false,
            move |v, _, _| v.plugin_flag(key, hide),
        )
        .w(px(40.))
        .h(px(20.))
        .bg(dialog_style::entry(0x171719))
        .border_0()
        .text_color(rgb(if on && hide {
            dialog_style::current().map_or(0xef9784, |c| c.alert())
        } else {
            surface(if on { GOLD } else { MUTED })
        }))
    }
    fn header(&self, cx: &Context<Live>, width: f32, format_width: f32) -> Div {
        let mut line = pack().h(px(25.)).flex_none().bg(rgb(surface(BAR)));
        for (i, t, w) in [
            (1, crate::tr("Избр."), 40.),
            (2, crate::tr("Скрыт"), 40.),
            (0, crate::tr("Тип"), format_width),
            (3, crate::tr("Имя"), 0.),
            (4, crate::tr("Создатель"), 140.),
            (5, crate::tr("Вх/Вых"), 58.),
            (6, crate::tr("Редактор"), 103.),
            (7, crate::tr("В каналах"), 79.),
            (8, crate::tr("Категория"), 126.),
        ] {
            if !column(i, width) {
                continue;
            }
            line = line.child(
                tool(cx, ("mgr-col", i), t, self.sort == i, move |v, _, _| {
                    if let Some(m) = &mut v.manager {
                        m.reverse = m.sort == i && !m.reverse;
                        m.sort = i;
                        m.focus(0);
                    }
                })
                .rounded_none()
                .px_0()
                .text_size(px(11.))
                .map(|d| {
                    if w == 0. {
                        d.flex_1().min_w_0()
                    } else {
                        d.w(px(w))
                    }
                }),
            );
        }
        line
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let width = (v.dimensions.0 - 40.).clamp(400., 1350.);
        let height = (v.dimensions.1 - 40.).clamp(260., 688.);
        let p = &v.views.current;
        let cinema = v.cinema();
        let c = v.colors();
        let windows = s
            .music
            .effects
            .iter()
            .filter(|e| e.format.starts_with("Windows "))
            .count();
        let format_width = if cinema && windows > 0 { 98. } else { 38. };
        let usage = uses(s);
        let rows = self.rows(s, p, &usage);
        let index = self.index.min(rows.len().saturating_sub(1));
        let current = rows.get(index);
        let mut nav = stack()
            .p_1()
            .w(px(186.))
            .flex_none()
            .gap_1()
            .bg(dialog_style::panel(0x343436))
            .id("mgr-side")
            .overflow_y_scroll()
            .child(
                label(
                    if cinema {
                        crate::i18n::message(
                            "Найдено  {} из {}",
                            &[
                                format_args!("{}", rows.len()),
                                format_args!("{}", s.music.effects.len()),
                            ],
                        )
                    } else {
                        crate::tr("Искать").into()
                    },
                    INK,
                )
                .text_size(px(12.))
                .flex_none(),
            )
            .child(
                pack()
                    .flex_none()
                    .child(
                        label(
                            if self.query.is_empty() {
                                crate::tr("Имя, автор, метки…").into()
                            } else {
                                self.query.clone()
                            },
                            if self.query.is_empty() { MUTED } else { INK },
                        )
                        .bg(if self.replace {
                            dialog_style::selected(0x3e6287)
                        } else {
                            dialog_style::entry(BLACK)
                        })
                        .when(cinema, |b| {
                            b.rounded(px(4.))
                                .border_1()
                                .border_color(rgb(if self.replace { c.accent } else { c.edge }))
                        })
                        .h(px(22.))
                        .pt(px(2.))
                        .px_1()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .cursor_text()
                        .text_size(px(12.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                if let Some(m) = &mut v.manager {
                                    m.replace = true;
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(tool(cx, "mgr-clear", "×", false, |v, _, _| {
                        if let Some(m) = &mut v.manager {
                            m.query.clear();
                            m.replace = false;
                            m.focus(0);
                        }
                    })),
            );
        for (i, (_, t)) in FILTERS.iter().enumerate() {
            nav = nav.child(
                tool(
                    cx,
                    ("mgr-filter", i),
                    crate::tr(t),
                    self.filter == i,
                    move |v, _, _| {
                        if let Some(m) = &mut v.manager {
                            m.set_filter(i)
                        }
                    },
                )
                .justify_start(),
            );
        }
        nav = nav.child(div().flex_1()).child(
            label(crate::tr("Статистика плагинов"), INK)
                .text_size(px(12.))
                .flex_none(),
        );
        let mut lv2 = 0;
        let mut vst3 = 0;
        let mut favorites = 0;
        let mut hidden = 0;
        let mut own_window = 0;
        for e in &s.music.effects {
            lv2 += usize::from(e.format == "LV2");
            vst3 += usize::from(e.format == "VST3");
            favorites += usize::from(p.favorite(e.key));
            hidden += usize::from(p.hidden(e.key));
            own_window += usize::from(native(e));
        }
        let stats = [("LV2", lv2), ("VST3", vst3)]
            .into_iter()
            .chain(cinema.then_some(("Windows VST", windows)))
            .chain([
                (crate::tr("Избранные"), favorites),
                (crate::tr("Скрытые"), hidden),
                (crate::tr("Своё окно"), own_window),
            ]);
        for (title, num) in stats {
            nav = nav.child(
                pack()
                    .flex_none()
                    .child(label(title, MUTED).text_size(px(12.)).flex_1())
                    .child(label(num.to_string(), INK).text_size(px(12.))),
            );
        }
        nav = nav.child(tool(
            cx,
            "mgr-prefs",
            if cinema {
                crate::tr("Параметры плагинов")
            } else {
                crate::tr("Настройки для плагинов")
            },
            false,
            |v, _, _| {
                v.manager = None;
                v.show_preferences(5);
            },
        ));
        nav = nav.child(tool(
            cx,
            "mgr-windows",
            if cinema {
                crate::tr("Хост и Windows VST…")
            } else {
                "Windows VST…"
            },
            false,
            |v, _, _| v.windows_vst(),
        ));
        let mut list = stack()
            .flex_1()
            .id("mgr-list")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .bg(dialog_style::entry(0x101011));
        for (i, e) in rows.iter().enumerate() {
            let hidden = p.hidden(e.key);
            let ink = if hidden { MUTED } else { INK };
            let cell = |text: String, w: f32, col| {
                label(text, col)
                    .text_size(px(12.))
                    .w(px(w))
                    .flex_none()
                    .truncate()
            };
            let n = count(&usage, e);
            let line = pack()
                .h(px(22.))
                .flex_none()
                .overflow_hidden()
                .cursor_pointer()
                .when(i == index, |b| b.bg(dialog_style::selected(0x285473)))
                .when(i != index || !cinema, |b| {
                    b.hover(|b| b.bg(dialog_style::hover(0x35485a)))
                })
                .child(self.choice(cx, e.key, false, p.favorite(e.key)))
                .child(self.choice(cx, e.key, true, hidden))
                .when(column(0, width), |b| {
                    b.child(cell(e.format.clone(), format_width, MUTED))
                })
                .child(
                    label(e.name.clone(), ink)
                        .text_size(px(12.))
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .when(column(4, width), |b| {
                    b.child(cell(e.maker.clone(), 140., ink))
                })
                .when(column(5, width), |b| {
                    b.child(cell(format!("{} → {}", e.inputs, e.outputs), 58., ink))
                })
                .when(column(6, width), |b| {
                    b.child(if native(e) {
                        cell(
                            crate::i18n::message("Окно {}", &[format_args!("{}", e.format)]),
                            103.,
                            GREEN,
                        )
                    } else {
                        cell(crate::tr("Регуляторы").into(), 103., MUTED)
                    })
                })
                .when(column(7, width), |b| {
                    b.child(cell(n.to_string(), 79., if n > 0 { GREEN } else { MUTED }))
                })
                .when(column(8, width), |b| {
                    b.child(cell(
                        e.category.trim_end_matches(" Plugin").into(),
                        126.,
                        ink,
                    ))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        if let Some(m) = &mut v.manager {
                            m.index = i;
                        }
                        cx.notify();
                    }),
                );
            list = list.child(line);
        }
        let mut info = stack()
            .p_1()
            .flex_none()
            .gap(px(2.))
            .bg(dialog_style::raised(0x1e1e1e))
            .overflow_hidden();
        if let Some(e) = current {
            let key = e.key;
            let mut editor = pack().h(px(23.)).flex_none().child(
                label(format!("{} · {} → {}", e.name, e.inputs, e.outputs), INK)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            );
            if e.format.starts_with("Windows ") || native_ui::has_module(&e.uri) {
                if cinema && width < 670. {
                    info = info.child(editor);
                    editor = pack().h(px(23.)).flex_none();
                }
                for (i, mode) in [Mode::Default, Mode::Native, Mode::Generic]
                    .into_iter()
                    .enumerate()
                {
                    editor = editor.child(tool(
                        cx,
                        ("mgr-mode", i),
                        if cinema && width < 510. {
                            [
                                crate::tr("Авто"),
                                crate::tr("Окно"),
                                crate::tr("Регуляторы"),
                            ][i]
                        } else {
                            mode.label()
                        },
                        p.editors.current(Some(key)) == mode,
                        move |v, _, _| v.change(|p| p.editors.set(Some(key), mode)),
                    ));
                }
            }
            let channels = usage.get(e.uri.as_str()).map_or_else(
                || crate::tr("Нет вставок в каналах").into(),
                |r| r.join("   ·   "),
            );
            info = info
                .child(editor)
                .child(
                    label(format!("{}  ·  {}", e.maker, e.category), MUTED)
                        .truncate()
                        .text_size(px(12.)),
                )
                .child(label(e.uri.clone(), MUTED).text_size(px(12.)).truncate())
                .child(label(channels, INK).text_size(px(12.)).truncate());
        } else {
            info = info.child(label(crate::tr("Совпадений нет"), MUTED));
        }
        let content = div()
            .flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(nav)
            .child(
                stack()
                    .flex_1()
                    .child(self.header(cx, width, format_width))
                    .child(list)
                    .child(info),
            );
        let shortcuts = if width >= 735. {
            crate::tr(
                "Ctrl+F  Поиск     Tab  Фильтр     Enter  Избранное     Delete  Скрыть     Ctrl+Z  Отменить     Esc  Закрыть",
            )
        } else {
            crate::tr("Ctrl+F  Поиск     Enter  Избранное     Delete  Скрыть     Esc  Закрыть")
        };
        let offset = v.dialog_offset(width, height, false);
        let body = stack()
            .w(px(width))
            .h(px(height))
            .border_1()
            .shadow_lg()
            .when(cinema, |b| {
                // dialog_title extends above the content. Keep its top inside
                // the viewport and preserve the original space for the list.
                b.relative()
                    .left(offset.x)
                    .top(offset.y + px(13.5))
                    .h(px(height - 27.))
                    .bg(rgb(c.panel))
                    .border_color(rgb(c.edge))
                    .rounded_b(px(6.))
                    .child(v.dialog_title(
                        cx,
                        crate::tr("Управление плагинами"),
                        |v| v.manager = None,
                    ))
            })
            .when(!cinema, |b| {
                b.overflow_hidden()
                    .bg(rgb(0x383839))
                    .border_color(rgb(BLACK))
                    .child(
                        pack()
                            .px_2()
                            .h(px(30.))
                            .flex_none()
                            .bg(rgb(0x252527))
                            .child(
                                label(crate::tr("Управление плагинами"), INK)
                                    .flex_1()
                                    .truncate(),
                            )
                            .child(
                                label(
                                    crate::i18n::message(
                                        "Эффекты   ·   {} из {}",
                                        &[
                                            format_args!("{}", rows.len()),
                                            format_args!("{}", s.music.effects.len()),
                                        ],
                                    ),
                                    MUTED,
                                )
                                .text_size(px(12.)),
                            )
                            .child(tool(
                                cx,
                                "mgr-search",
                                crate::tr("Поиск и хост…"),
                                false,
                                |v, _, _| v.windows_vst(),
                            ))
                            .child(tool(cx, "mgr-x", "×", false, |v, _, _| v.manager = None)),
                    )
            })
            .child(content)
            .child(
                pack()
                    .h(px(27.))
                    .flex_none()
                    .px_2()
                    .child(label(shortcuts, MUTED).truncate().text_size(px(11.))),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(body)
    }
}
fn column(i: usize, width: f32) -> bool {
    width
        >= match i {
            0 => 790.,
            4 => 940.,
            5 => 740.,
            6 => 590.,
            7 => 820.,
            8 => 1140.,
            _ => 0.,
        }
}
#[cfg(test)]
mod tests {
    use super::Layout;
    #[test]
    fn visibility_follows_ardour_status_but_is_independent_of_other_slots() {
        let mut p = Layout::default();
        let orig = p;
        p.set_plugin_flag(63, true, true);
        assert!(p.hidden(63) && !p.favorite(63));
        p.set_plugin_flag(63, false, true);
        assert!(!p.hidden(63) && p.favorite(63));
        p.set_plugin_flag(63, false, false);
        assert_eq!(p, orig);
        let legacy = serde_json::to_value(p).unwrap();
        assert_eq!(legacy["favorites"], 127);
        for k in [64, 127, 128, 255, 256, 1023] {
            p.set_plugin_flag(k, true, true);
            assert!(p.hidden(k) && !p.favorite(k) && !p.hidden(0) && !p.hidden(63));
        }
        let bytes = serde_json::to_vec(&p).unwrap();
        assert_eq!(Layout::decode(&bytes), Some(p));
        p.favorites.set(255, true);
        assert!(Layout::decode(&serde_json::to_vec(&p).unwrap()).is_none());
        p.favorites.set(255, false);
        p.set_plugin_flag(0, false, true);
        p.set_plugin_flag(0, true, true);
        assert!(!p.favorite(0) && p.hidden(0));
        let bytes = serde_json::to_vec(&p).unwrap();
        assert_eq!(Layout::decode(&bytes), Some(p));
        p.favorites.set(0, true);
        assert!(Layout::decode(&serde_json::to_vec(&p).unwrap()).is_none());
    }
}
