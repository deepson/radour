// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-01/02/03/06/09. A presentation of existing editor commands.
//! Tab visibility affects navigation only. No hidden page loses its shortcut.
use super::*;
mod art;
pub(super) use art::glyph;
pub(super) const MAIN: usize = 24;
pub(super) const TITLE: f32 = 44.;
pub(super) const TRANSPORT: f32 = 52.;
pub(super) const DOCK: f32 = 32.;
pub(super) const TRAY_HEIGHT: u16 = 232;
mod theme;
pub(super) use theme::{Palette, Theme};
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Tabs {
    pub editor: bool,
    pub mixer: bool,
    pub recorder: bool,
    pub cues: bool,
    pub piano: bool,
    pub classic: bool,
}
impl Default for Tabs {
    fn default() -> Self {
        Self {
            editor: true,
            mixer: true,
            recorder: false,
            cues: false,
            piano: false,
            classic: false,
        }
    }
}
impl Tabs {
    fn visible(self) -> impl Iterator<Item = (Page, &'static str, &'static str)> {
        [
            (self.editor, Page::Editor, "edit", crate::tr("Редактор")),
            (self.mixer, Page::Mixer, "mixer", crate::tr("Микшер")),
            (self.recorder, Page::Recorder, "mic", crate::tr("Рекордер")),
            (self.cues, Page::Cues, "queue", crate::tr("Очередь")),
            (self.piano, Page::Piano, "piano", crate::tr("Пианоролл")),
        ]
        .into_iter()
        .filter(|x| x.0)
        .map(|(_, page, icon, title)| (page, icon, title))
    }
}
impl Layout {
    pub(super) fn cinema_layout(&mut self) {
        self.tabs.classic = false;
        self.page = Page::Editor;
        self.devices = true;
        self.strip = false;
        self.regions = false;
        self.side = 376;
        self.tray = TRAY_HEIGHT;
        self.ruler = true;
        self.video = true;
        self.timing.dialogue = true;
        self.mixer_top = false;
        self.hide_summary = false;
    }
    pub(super) fn bottom_mixer(&mut self, open: bool) {
        if open {
            self.page = Page::Split;
            self.devices = false;
            self.mixer_top = false;
        } else if self.page == Page::Split && !self.mixer_top {
            self.page = Page::Editor;
        }
    }
}
impl Live {
    fn divider_chrome(&self) -> Div {
        div()
            .flex_none()
            .w(px(1.))
            .h(px(21.))
            .bg(rgb(self.colors().edge))
            .mx(px(6.))
    }

    fn button(
        &self,
        cx: &Context<Live>,
        id: &'static str,
        icon: &'static str,
        tip: &'static str,
        on: bool,
        f: impl Fn(&mut Live, &mut Window, &mut Context<Live>) + 'static,
    ) -> Stateful<Div> {
        let ink = match id {
            "record" if !on => self.colors().alert(),
            "record" => 0xffffff,
            "play" if on => self.colors().base,
            "play" | "stop" => self.colors().text,
            _ if on => self.colors().accent,
            _ => self.colors().sub,
        };
        let bg = match id {
            "play" if on => self.colors().accent,
            "record" if on => 0xd34057,
            _ if on => self.colors().hot(),
            "play" | "stop" | "record" | "home" | "end" | "click" | "loop" => self.colors().button,
            _ => 0,
        };
        let hover = tint(self.colors().accent, self.colors().button, 32);
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(px(30.))
            .rounded(px(6.))
            .when(bg != 0, |b| b.bg(rgb(bg)))
            .when(id == "play", |b| b.w(px(41.)))
            .cursor_pointer()
            .hover(move |b| {
                b.bg(rgb(match id {
                    "close" => 0xb13954,
                    "play" if on => tint(hover, 0xffffff, 72),
                    "record" if on => 0xf14860,
                    _ => hover,
                }))
            })
            .on_click(cx.listener(move |v, _, w, cx| {
                v.focus.focus(w, cx);
                if id != "main-menu" {
                    v.dismiss_menu();
                }
                f(v, w, cx);
                cx.notify()
            }))
            .child(glyph(
                icon,
                ink,
                if matches!(id, "play" | "stop" | "record" | "main-menu") {
                    19.
                } else {
                    17.
                },
            ))
            .tooltip(move |_, app| app.new(|_| icons::Hint(tip.into())).into())
    }
    pub(super) fn show_devices(&mut self, open: bool) {
        let docked = self.cinema() && self.views.current.page == Page::Split;
        self.change(|p| {
            if open && docked {
                p.page = Page::Editor
            }
            p.devices = open;
        })
    }
    pub(super) fn cinema(&self) -> bool {
        !self.classic_header && !self.expanded_header && !self.views.current.tabs.classic
    }
    pub(super) fn cinema_header(
        &self,
        cx: &Context<Self>,
        s: &State,
        width: f32,
        p: Layout,
    ) -> Div {
        let version = s.active_version();
        let name = format!(
            "{}{}{}",
            if s.snap.session.dirty { "•  " } else { "" },
            s.model.name,
            if version == s.model.name {
                String::new()
            } else {
                format!("   /   {version}")
            }
        );
        let drag = |e: &MouseDownEvent, w: &mut Window, _: &mut App| {
            if e.click_count == 2 {
                w.zoom_window()
            } else {
                w.start_window_move()
            }
        };
        let mut bar = pack()
            .h(px(TITLE))
            .w_full()
            .overflow_hidden()
            .px(px(8.))
            .bg(rgb(self.colors().panel))
            .border_b_1()
            .border_color(rgb(self.colors().base))
            .when(width >= 780., |b| {
                b.child(
                    pack()
                        .px_1()
                        .h_full()
                        .gap(px(8.))
                        .child(glyph("wave", self.colors().accent, 25.))
                        .child(
                            label("Radour", self.colors().text)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(15.)),
                        )
                        .on_mouse_down(MouseButton::Left, drag),
                )
            })
            .child(
                self.button(
                    cx,
                    "main-menu",
                    "menu",
                    crate::tr("Главное меню"),
                    self.menu == Some(MAIN),
                    |v, _, _| {
                        if v.menu == Some(MAIN) {
                            v.dismiss_menu()
                        } else {
                            v.open_header(MAIN, point(px(8.), px(TITLE)))
                        }
                    },
                )
                .mx(px(4.)),
            )
            .child(self.divider_chrome())
            .child(
                label(name, self.colors().text)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(14.))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .line_height(px(TITLE))
                    .truncate()
                    .on_mouse_down(MouseButton::Left, drag),
            )
            .when(self.offline, |b| {
                b.child(tool(
                    cx,
                    "retry",
                    crate::tr("Подключить JACK"),
                    true,
                    |v, _, _| {
                        v.send(Action::Restart);
                        v.status = crate::tr("Подключаю JACK…").into()
                    },
                ))
            })
            .when(width >= 900., |b| {
                let rate = s.model.rate;
                let rate = if rate.is_multiple_of(1000) {
                    format!("{}", rate / 1000)
                } else {
                    format!("{}", rate as f64 / 1000.)
                };
                b.child(
                    label(
                        crate::i18n::message(
                            "{rate} кГц   ·   {} отсч.",
                            &[
                                format_args!("{rate}"),
                                format_args!("{}", s.snap.session.block_size),
                            ],
                        ),
                        self.colors().sub,
                    )
                    .text_size(px(12.))
                    .flex_none(),
                )
                .child(self.divider_chrome())
            })
            .child(
                self.button(
                    cx,
                    "prefs",
                    "gear",
                    crate::tr("Параметры  ·  ПКМ — оформление и вкладки"),
                    self.preferences.is_some(),
                    |v, _, _| v.show_preferences(0),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, _, _, cx| {
                        cx.stop_propagation();
                        v.show_preferences(8);
                        cx.notify()
                    }),
                ),
            )
            .child(
                self.button(
                    cx,
                    "patchbay",
                    "route",
                    crate::tr("Коммутация аудио  ·  ПКМ — MIDI"),
                    false,
                    |v, w, cx| v.run_shortcut(5, 9, w, cx),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, _, w, cx| {
                        cx.stop_propagation();
                        v.run_shortcut(5, 10, w, cx);
                        cx.notify()
                    }),
                ),
            )
            .child(self.button(
                cx,
                "plugins",
                "fx",
                crate::tr("Менеджер плагинов"),
                self.manager.is_some(),
                |v, _, _| v.show_manager(),
            ))
            .when(width >= 860., |b| {
                b.child(self.button(
                    cx,
                    "files",
                    "folder",
                    crate::tr("Импорт аудио и MIDI"),
                    false,
                    |v, w, cx| v.run_shortcut(0, 8, w, cx),
                ))
            })
            .when(width >= 1180., |b| {
                b.child(self.button(
                    cx,
                    "keys",
                    "key",
                    crate::tr("Сочетания клавиш"),
                    false,
                    |v, _, _| v.show_preferences(3),
                ))
            });
        let labels = width
            > 605. + p.tabs.visible().count() as f32 * 110. + if width >= 900. { 180. } else { 0. };
        if p.tabs.visible().next().is_some() {
            bar = bar.child(self.divider_chrome());
        }
        for (page, icon, text) in p.tabs.visible() {
            let active = p.page == page || (p.page == Page::Split && page == Page::Editor);
            bar = bar.child(
                self.button(cx, icon, icon, text, active, move |v, _, _| {
                    v.dismiss_menu();
                    if !active {
                        v.show(page)
                    }
                })
                .when(labels, |b| {
                    b.w_auto().px(px(10.)).gap(px(7.)).child(
                        label(
                            text,
                            if active {
                                self.colors().accent
                            } else {
                                self.colors().sub
                            },
                        )
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM),
                    )
                }),
            );
        }
        bar.child(self.divider_chrome())
            .child(self.button(
                cx,
                "min",
                "minus",
                crate::tr("Свернуть"),
                false,
                |_, w, _| w.minimize_window(),
            ))
            .child(self.button(
                cx,
                "max",
                "win",
                crate::tr("Развернуть или восстановить"),
                false,
                |_, w, _| w.zoom_window(),
            ))
            .child(self.button(
                cx,
                "close",
                "close",
                crate::tr("Закрыть"),
                false,
                |v, w, _| {
                    if v.close() {
                        w.remove_window()
                    }
                },
            ))
    }
    pub(super) fn cinema_transport(
        &self,
        cx: &Context<Self>,
        s: &State,
        width: f32,
        p: Layout,
    ) -> Div {
        let t = &s.snap.session.transport;
        let a = t.analysis.as_ref();
        let rec = s.punch.is_some();
        let editor = matches!(p.page, Page::Editor | Page::Split);
        let edge = |end: bool| {
            let (id, icon, tip) = if end {
                (
                    "end",
                    "next",
                    crate::tr("Конец сессии  ·  ПКМ к следующему региону"),
                )
            } else {
                (
                    "home",
                    "prev",
                    crate::tr("Начало сессии  ·  ПКМ к предыдущему региону"),
                )
            };
            self.button(cx, id, icon, tip, false, move |v, _, _| v.session_edge(end))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.jump(end);
                        cx.notify()
                    }),
                )
        };
        let wide = width >= 1360.;
        let compact = width < 1050.;
        let mut bar = pack()
            .w_full()
            .h(px(TRANSPORT))
            .px(px(if compact { 5. } else { 12. }))
            .overflow_hidden()
            .bg(rgb(self.colors().raised))
            .border_b_1()
            .border_color(rgb(self.colors().base))
            .child(
                pack()
                    .gap(px(4.))
                    .when(width >= 730., |b| b.child(edge(false)))
                    .child(self.button(
                        cx,
                        "stop",
                        "stop",
                        crate::tr("Стоп  ·  Пробел"),
                        false,
                        |v, _, _| v.send(Action::Stop),
                    ))
                    .child(self.button(
                        cx,
                        "play",
                        "play",
                        crate::tr("Воспроизведение  ·  Пробел"),
                        t.rolling,
                        |v, _, _| v.toggle(),
                    ))
                    .child(
                        self.button(
                            cx,
                            "record",
                            "rec",
                            crate::tr("Запись  ·  Shift+Space  ·  ПКМ режим записи"),
                            rec,
                            |v, _, _| v.record(),
                        )
                        .when(!rec && !self.record_targets.is_empty(), |b| {
                            b.border_1().border_color(rgb(self.colors().alert()))
                        })
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let route = v.record_targets.first().unwrap_or(&v.selected).clone();
                                if !route.is_empty() {
                                    v.pick(patchbay::Picker::Take(route), e.position)
                                }
                                cx.notify()
                            }),
                        ),
                    )
                    .when(width >= 730., |b| b.child(edge(true)))
                    .when(width >= 800., |b| {
                        b.child(
                            self.button(
                                cx,
                                "loop",
                                "loop",
                                crate::tr("Петля"),
                                a.is_some_and(|x| x.loop_play),
                                |v, _, _| v.transport_action("loop"),
                            )
                            .ml_1(),
                        )
                        .child(self.button(
                            cx,
                            "click",
                            "metro",
                            crate::tr("Метроном"),
                            a.is_some_and(|x| x.click),
                            |v, _, _| v.transport_action("click"),
                        ))
                    }),
            )
            .child(self.divider_chrome())
            .child(
                self.clock_face(cx, s, 1, if compact { 128. } else { 178. }, compact)
                    .text_color(rgb(self.colors().accent))
                    .bg(rgb(self.colors().base))
                    .h(px(36.))
                    .line_height(px(36.))
                    .when(!compact, |b| b.text_size(px(21.)))
                    .rounded(px(6.))
                    .flex_none(),
            )
            .when(wide || (!editor && width >= 990.), |b| {
                b.child(
                    label(
                        format!("{:.2}  BPM", a.map_or(s.music.bpm, |a| a.bpm)),
                        self.colors().text,
                    )
                    .ml_3()
                    .text_size(px(13.)),
                )
                .child(self.divider_chrome())
                .child(
                    label(
                        format!("{}/{}", s.music.meter[0], s.music.meter[1]),
                        self.colors().sub,
                    )
                    .text_size(px(13.)),
                )
            })
            .child(div().flex_1().min_w_0());
        if editor {
            use edit::Mode;
            if width >= 880. {
                for (id, icon, caption, mode) in [
                    (
                        "smart",
                        "smart",
                        crate::tr("Универсальный инструмент"),
                        Mode::Smart,
                    ),
                    ("objects", "pointer", crate::tr("Объекты"), Mode::Object),
                    (
                        "range",
                        "select",
                        crate::tr("Выделение времени"),
                        Mode::Range,
                    ),
                    ("cut", "cut", crate::tr("Разрезать область"), Mode::Cut),
                    ("points", "pen", crate::tr("Рисовать огибающую"), Mode::Draw),
                    ("stretch", "stretch", crate::tr("Растяжение"), Mode::Stretch),
                ] {
                    let active = self.edit.mode == mode && !self.edit.is_automation();
                    bar = bar.child(self.button(cx, id, icon, caption, active, move |v, _, _| {
                        if mode == Mode::Smart {
                            v.edit.toggle_smart()
                        } else {
                            v.switch_mode(mode)
                        }
                    }));
                }
            }
            if width >= 1050. {
                bar = bar
                    .child(self.divider_chrome())
                    .child(self.button(
                        cx,
                        "snap",
                        "magnet",
                        crate::tr("Привязка к сетке"),
                        p.timing.snap,
                        |v, _, _| v.change(|p| p.timing.snap = !p.timing.snap),
                    ))
                    .child(self.cinema_grid(cx, s, p));
            }
            bar = bar
                .child(div().flex_1().min_w_0())
                .when(width >= 1210., |b| {
                    b.child(self.button(
                        cx,
                        "undo",
                        "undo",
                        crate::tr("Отменить"),
                        false,
                        |v, _, _| v.send(Action::Undo),
                    ))
                    .child(self.button(
                        cx,
                        "redo",
                        "redo",
                        crate::tr("Вернуть"),
                        false,
                        |v, _, _| v.send(Action::Redo),
                    ))
                    .child(self.divider_chrome())
                })
                .when(width >= 1110., |b| {
                    b.child(self.button(
                        cx,
                        "less-z",
                        "minus",
                        crate::tr("Отдалить"),
                        false,
                        |v, _, _| v.zoom(-1),
                    ))
                    .child(self.button(
                        cx,
                        "full-z",
                        "fit",
                        crate::tr("Показать всю сессию"),
                        false,
                        |v, _, _| v.go_view("all"),
                    ))
                    .child(self.button(
                        cx,
                        "more-z",
                        "plus",
                        crate::tr("Приблизить"),
                        false,
                        |v, _, _| v.zoom(1),
                    ))
                    .child(self.divider_chrome())
                })
                .child(self.button(
                    cx,
                    "track-auto",
                    "curve",
                    crate::tr("Автоматизация фейдера  ·  A"),
                    self.edit.is_automation(),
                    |v, _, _| v.toggle_lane(),
                ))
                .child(self.button(
                    cx,
                    "video-line",
                    "video",
                    crate::tr("Видеолинейка"),
                    p.ruler,
                    |v, _, _| v.change(|p| p.ruler = !p.ruler),
                ))
                .child(self.button(
                    cx,
                    "cue-line",
                    "cue",
                    crate::tr("Реплики на линейке"),
                    p.timing.dialogue,
                    |v, _, _| {
                        v.change(|p| {
                            p.timing.dialogue = !p.timing.dialogue;
                            if !p.timing.dialogue {
                                p.cue_tools = false;
                            }
                        })
                    },
                ))
                .child(self.divider_chrome())
                .child(self.button(
                    cx,
                    "strip-tab",
                    "panel",
                    crate::tr("Полоса канала"),
                    p.strip,
                    |v, _, _| v.change(|p| p.strip = !p.strip),
                ))
                .child(self.button(
                    cx,
                    "split",
                    "bottom",
                    crate::tr("Микшер снизу"),
                    p.page == Page::Split && !p.mixer_top,
                    |v, _, _| v.change(|p| p.bottom_mixer(p.page != Page::Split || p.mixer_top)),
                ))
                .child(self.button(
                    cx,
                    "strip-details",
                    "chain",
                    crate::tr("Цепочка канала  ·  F6"),
                    p.devices,
                    |v, _, _| v.toggle_devices(),
                ))
                .child(self.button(
                    cx,
                    "v-panel",
                    "panelR",
                    crate::tr("Монитор и реплики  ·  F7"),
                    p.video,
                    |v, _, _| v.toggle_video(),
                ))
                .when(width >= 680., |b| {
                    b.child(self.button(
                        cx,
                        "browser",
                        "folder",
                        crate::tr("Списки редактора"),
                        p.regions,
                        |v, _, _| v.change(|p| p.regions = !p.regions),
                    ))
                });
        } else if p.page == Page::Mixer {
            bar = bar
                .child(self.button(
                    cx,
                    "strip-tab",
                    "panel",
                    crate::tr("Список каналов"),
                    p.routes,
                    |v, _, _| v.change(|p| p.routes = !p.routes),
                ))
                .child(self.button(
                    cx,
                    "restore-strips",
                    "grid",
                    crate::tr("Показать все каналы"),
                    false,
                    |v, _, _| v.reveal_all(),
                ))
                .child(self.button(
                    cx,
                    "strip-details",
                    "chain",
                    crate::tr("Цепочка канала  ·  F6"),
                    p.devices,
                    |v, _, _| v.toggle_devices(),
                ));
        }
        bar
    }
    pub(super) fn cinema_dock(&self, cx: &Context<Self>, s: &State, mixer: bool) -> Div {
        let name = self.selected_strip(s).map_or_else(
            || crate::tr("Канал").to_string(),
            |r| {
                if r.master {
                    crate::tr("Мастер").to_string()
                } else {
                    r.name.clone()
                }
            },
        );
        let mut bar = pack()
            .h(px(DOCK))
            .w_full()
            .bg(rgb(self.colors().panel))
            .px(px(9.))
            .gap(px(8.))
            .child(glyph("wave", self.colors().accent, 17.))
            .child(
                label(name, self.colors().text)
                    .w(px(150.))
                    .truncate()
                    .text_size(px(13.)),
            );
        for (id, title, active) in [
            ("dock-chain", crate::tr("Цепочка"), !mixer),
            ("dock-mixer", crate::tr("Микшер"), mixer),
        ] {
            bar = bar.child(
                div()
                    .id(id)
                    .flex()
                    .h_full()
                    .items_center()
                    .px_3()
                    .cursor_pointer()
                    .hover(|b| b.bg(rgb(self.colors().raised)))
                    .border_b_2()
                    .border_color(rgb(if active {
                        self.colors().accent
                    } else {
                        self.colors().panel
                    }))
                    .child(
                        label(
                            title,
                            if active {
                                self.colors().accent
                            } else {
                                self.colors().sub
                            },
                        )
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM),
                    )
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.focus.focus(w, cx);
                        if !active {
                            v.change(|p| {
                                if mixer {
                                    p.page = Page::Editor;
                                    p.devices = true;
                                } else {
                                    p.bottom_mixer(true)
                                }
                            })
                        }
                        cx.notify()
                    })),
            );
        }
        bar.child(div().flex_1().min_w_0()).child(self.button(
            cx,
            "dock-close",
            "down",
            crate::tr("Свернуть нижнюю панель"),
            false,
            move |v, _, _| {
                v.change(|p| {
                    if mixer {
                        p.bottom_mixer(false)
                    } else {
                        p.devices = false
                    }
                })
            },
        ))
    }
    pub(super) fn cinema_peak(&self, s: &State, width: f32) -> Div {
        let (source, value) = if s.punch.is_some() {
            (crate::tr("Вход"), self.input_peak)
        } else {
            (crate::tr("Мастер"), s.snap.session.transport.master_peak_db)
        };
        let db = value.unwrap_or(-100.);
        let span = if width > 1350. { 155. } else { 76. };
        let peak = if db >= 0. {
            self.colors().alert()
        } else if db > -6. {
            self.colors().needle
        } else {
            self.colors().mint()
        };
        pack()
            .pl_2()
            .gap_2()
            .child(glyph("phone", self.colors().sub, 16.))
            .child(label(source, self.colors().sub))
            .child(
                div()
                    .w(px(span))
                    .h(px(7.))
                    .bg(rgb(self.colors().base))
                    .rounded(px(2.))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(px(span * ((db + 60.) / 60.).clamp(0., 1.)))
                            .bg(rgb(peak)),
                    ),
            )
            .child(
                label(
                    if db > -90. {
                        format!("{db:.1} dB")
                    } else {
                        "−∞ dB".into()
                    },
                    if db >= 0. {
                        self.colors().alert()
                    } else {
                        self.colors().sub
                    },
                )
                .w(px(61.))
                .text_center(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Page, Theme, json};
    #[test]
    fn old_profiles_keep_their_panels_and_gain_default_tabs() {
        let p = Layout {
            strip: true,
            devices: false,
            video: true,
            side: 450,
            page: Page::Recorder,
            ..Layout::default()
        };
        let mut old = json!(p);
        old.as_object_mut().unwrap().remove("theme");
        old.as_object_mut().unwrap().remove("tabs");
        let p2 = Layout::decode(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(p, p2);
        assert_eq!(
            p2.tabs.visible().map(|t| t.0).collect::<Vec<_>>(),
            [Page::Editor, Page::Mixer]
        );
        assert_eq!(p2.theme, Theme::Cinema);
    }
    #[test]
    fn themes_and_custom_tabs_survive_dock_changes_and_roundtrip() {
        for (theme, _) in Theme::ALL {
            let mut p = Layout {
                theme,
                ..Layout::default()
            };
            p.tabs.recorder = true;
            p.tabs.piano = true;
            p.cinema_layout();
            assert!(p.video && p.devices && !p.strip);
            assert_eq!(p.tabs.visible().count(), 4);
            p.bottom_mixer(true);
            assert!(p.page == Page::Split && !p.devices && !p.mixer_top);
            p.bottom_mixer(false);
            assert_eq!(p.page, Page::Editor);
            assert_eq!(p.theme, theme);
            assert_eq!(Layout::decode(&serde_json::to_vec(&p).unwrap()).unwrap(), p);
        }
    }
    #[test]
    fn readable_foreground_on_each_workspace_surface() {
        fn luminance(c: u32) -> f64 {
            let channel = |shift: u32| {
                let s = f64::from((c >> shift) & 255) / 255.;
                if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        for (theme, _) in Theme::ALL {
            let c = theme.palette();
            for surface in [c.base, c.raised, c.panel, c.button, c.hot()] {
                let (a, b) = (luminance(surface), luminance(c.text));
                assert!(
                    (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                    "{theme:?} {surface:x}"
                );
            }
        }
    }
}
