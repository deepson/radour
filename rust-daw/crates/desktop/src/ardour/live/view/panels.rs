// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

pub(super) struct Monitor {
    focus: FocusHandle,
    owner: WeakEntity<Live>,
    frame: Option<Arc<RenderImage>>,
    line: String,
}
fn picture(image: Option<&Arc<RenderImage>>, caption: &str) -> Div {
    div()
        .size_full()
        .relative()
        .flex()
        .justify_center()
        .items_center()
        .overflow_hidden()
        .bg(rgb(0x080808))
        .when_some(image, |d, frame| {
            d.child(
                img(frame.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            )
        })
        .when(image.is_none(), |d| {
            d.child(label(crate::tr("Ожидание кадра"), MUTED))
        })
        .when(!caption.is_empty(), |d| {
            d.child(
                label(caption.to_owned(), 0xffffff)
                    .bg(rgba(0x000000b0))
                    .absolute()
                    .bottom(px(9.))
                    .max_w_full()
                    .text_center()
                    .px_1(),
            )
        })
}
impl Render for Monitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        picture(self.frame.as_ref(), &self.line)
            .track_focus(&self.focus)
            .text_size(px(16.))
            .text_color(rgb(INK))
            .on_key_down(cx.listener(
                |v, k: &KeyDownEvent, w, cx| match k.keystroke.key.as_str() {
                    "escape" | "f11" => w.remove_window(),
                    "space" => {
                        let _ = v.owner.update(cx, |v, cx| {
                            v.toggle();
                            cx.notify()
                        });
                    }
                    _ => (),
                },
            ))
            .on_mouse_down(MouseButton::Left, |e, w, _| {
                if e.click_count == 2 {
                    w.remove_window()
                } else {
                    w.start_window_move()
                }
            })
            .child(
                label("◢", MUTED)
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        cx.stop_propagation();
                        w.start_window_resize(ResizeEdge::BottomRight)
                    }),
            )
    }
}
fn subtitle(s: &State, pos: i64) -> String {
    let Some(cues) = &s.cues else {
        return String::new();
    };
    cues.window(pos, pos + 1)
        .filter(|&i| cues.bounds(i).1 > pos)
        .take(3)
        .map(|i| cues.row(i).text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}
impl Live {
    pub(super) fn float_video(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(window) = self.float.take() {
            let _ = window.update(cx, |_, w, _| w.remove_window());
            self.change(|p| {
                p.video = true;
                if !matches!(p.page, Page::Split | Page::Editor) {
                    p.page = Page::Editor;
                }
            });
            self.status = crate::tr("Видео возвращено в редактор").into();
            self.focus.focus(w, cx);
            return;
        }
        if self.video.is_none() {
            self.status =
                crate::tr("Для видео выберите файл через --video или откройте --workspace").into();
            return;
        }
        let current = w.display(cx).map(|d| d.id());
        let target = cx
            .displays()
            .iter()
            .find(|d| Some(d.id()) != current)
            .map(|d| d.id())
            .or(current);
        let b = Bounds::centered(target, size(px(512.), px(288.)), cx);
        let owner = cx.weak_entity();
        let initial = self.video.as_ref().and_then(|v| v.img.clone());
        let result = cx.open_window(
            WindowOptions {
                titlebar: None,
                kind: WindowKind::Floating,
                display_id: target,
                window_decorations: Some(WindowDecorations::Client),
                window_bounds: Some(WindowBounds::Windowed(b)),
                window_min_size: Some(size(px(224.), px(126.))),
                ..Default::default()
            },
            move |w, cx| {
                w.set_window_title(crate::tr("Radour · Видео"));
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(w, cx);
                    Monitor {
                        focus,
                        owner,
                        frame: initial,
                        line: String::new(),
                    }
                })
            },
        );
        cx.spawn(async move |this, cx| {
            let opened = result.await;
            let _ = this.update(cx, |v, cx| {
                match opened {
                    Ok(handle) => {
                        if let Some(old) = v.float.replace(handle) {
                            let _ = old.update(cx, |_, w, _| w.remove_window());
                        }
                        v.change(|p| p.video = true);
                        v.status = crate::tr(
                            "Видео в отдельном окне    •    F11 или двойной щелчок для возврата",
                        )
                        .into();
                    }
                    Err(e) => {
                        v.status = crate::i18n::message("Окно видео · {e}", &[format_args!("{e}")])
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn update_video(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        p: Layout,
        scale: Scale,
        ruler: bool,
    ) {
        if let Some(handle) = self.float
            && (handle.read(cx).is_err() || !p.video)
        {
            let _ = handle.update(cx, |_, w, _| w.remove_window());
            self.float = None;
            self.status = if p.video {
                crate::tr("Видео в редакторе")
            } else {
                crate::tr("Видеомонитор закрыт")
            }
            .into();
            self.focus.focus(w, cx);
        }
        // The visible cursor can be ahead of the engine during a scrub or pending locate.
        let preview = self.visible_head(self.display_sample);
        if let (Some(s), Some(video)) = (&self.state, &mut self.video) {
            if let Some((sample, ticks)) = self.review_panel.as_ref().and_then(|p| p.still(s)) {
                video.request_still(sample, ticks);
            }
            video.poll(
                w,
                preview.max(0) as u64,
                s.model.rate,
                p.video && (self.float.is_some() || matches!(p.page, Page::Editor | Page::Split)),
                ruler.then_some((scale.start as f64, scale.span as f64)),
                &mut self.status,
            );
        }
        // The detached window owns another image reference and caption.
        // A replaced or failed decoder must also clear that window.
        if let Some(handle) = self.float {
            let (frame, text) = self
                .state
                .as_ref()
                .zip(self.video.as_ref())
                .map(|(s, video)| (video.img.clone(), subtitle(s, preview)))
                .unwrap_or_default();
            let _ = handle.update(cx, |m, w, cx| {
                let changed = match (&m.frame, &frame) {
                    (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                    (None, None) => false,
                    _ => true,
                };
                if changed || m.line != text {
                    if changed && let Some(old) = m.frame.take() {
                        let _ = w.drop_image(old);
                    }
                    m.frame = frame;
                    m.line = text;
                    cx.notify();
                }
            });
        }
    }
    pub(super) fn side_panel(&self, cx: &Context<Self>, s: &State, p: Layout, height: f32) -> Div {
        let width = p.side as f32;
        let c = self.colors();
        let modern = self.cinema();
        let mut panel = stack().h_full().w(px(width)).flex_none().bg(rgb(if modern {
            c.panel
        } else {
            0x242526
        }));
        if p.video && self.float.is_none() {
            let top = pack()
                .px_1()
                .h(px(if modern { 36. } else { 25. }))
                .bg(rgb(if modern { c.panel } else { BAR }))
                .child(
                    label(crate::tr("Видеомонитор"), if modern { c.text } else { INK })
                        .flex_1()
                        .truncate()
                        .pl_1(),
                )
                .child(self.panel_tool(cx, "pop", "↗  F11", false, |v, w, cx| {
                    v.float_video(w, cx)
                }))
                .child(self.panel_tool(cx, "hide-video", "×", false, |v, _, _| {
                    v.change(|p| p.video = false)
                }));
            let screen = if let Some(video) = &self.video {
                picture(
                    video.img.as_ref(),
                    &subtitle(s, self.visible_head(self.display_sample)),
                )
            } else if s.film.is_some() {
                picture(None, &subtitle(s, self.visible_head(self.display_sample)))
            } else {
                div().size_full().bg(rgb(BLACK)).p_2().child(label(
                    crate::tr("Откройте сессию с параметром --video ФАЙЛ"),
                    MUTED,
                ))
            };
            panel = panel.child(top).child(
                div()
                    .w_full()
                    .h(px((width * 0.5625).min(
                        (height - if s.film.is_some() { 144. } else { 74. }).max(60.),
                    )))
                    .flex_none()
                    .child(screen),
            );
            if let Some(film) = &s.film {
                let here = self.visible_head(self.display_sample);
                let clips = film["video"].as_array().unwrap();
                let i = clips.partition_point(|c| c["end"].as_i64().unwrap_or_default() <= here);
                let current = clips.get(i);
                let prev = if current.is_some_and(|c| c["start"] == here) {
                    i.saturating_sub(1)
                } else {
                    i.min(clips.len() - 1)
                };
                let seek = |k: usize| clips.get(k).and_then(|c| c["start"].as_i64());
                let (left, right) = (seek(prev), seek(i + 1));
                let title = current.map_or_else(
                    || crate::tr("Конец видео").to_string(),
                    |c| {
                        format!(
                            "{} / {}   {}",
                            i + 1,
                            clips.len(),
                            c["name"].as_str().unwrap_or("")
                        )
                    },
                );
                let bar = pack()
                    .px_1()
                    .h(px(25.))
                    .bg(rgb(BAR))
                    .flex_none()
                    .child(self.panel_tool(cx, "cut-prev", "◀", false, move |v, _, _| {
                        if let Some(at) = left {
                            v.send(Action::Seek(at))
                        }
                    }))
                    .child(self.panel_tool(cx, "frame-prev", "−1", false, |v, _, _| {
                        v.send(Action::Frame(false))
                    }))
                    .child(label(title, GOLD).flex_1().truncate())
                    .child(self.panel_tool(cx, "frame-next", "+1", false, |v, _, _| {
                        v.send(Action::Frame(true))
                    }))
                    .child(self.panel_tool(cx, "cut-next", "▶", false, move |v, _, _| {
                        if let Some(at) = right {
                            v.send(Action::Seek(at))
                        }
                    }));
                panel = panel.child(bar);
                for commands in [
                    &[
                        ("in", crate::tr("Срез слева")),
                        ("split", crate::tr("Разрез")),
                        ("out", crate::tr("Срез справа")),
                    ][..],
                    &[
                        ("left", "←"),
                        ("right", "→"),
                        ("remove", crate::tr("Убрать")),
                        ("undo", "↶"),
                        ("redo", "↷"),
                    ][..],
                ] {
                    let mut row = pack().px_1().h(px(24.)).bg(rgb(BAR)).flex_none();
                    for &(op, title) in commands {
                        let available = match op {
                            "undo" | "redo" => film[op] != 0,
                            "left" => i > 0 && current.is_some(),
                            "right" => right.is_some(),
                            "remove" => clips.len() > 1 && current.is_some(),
                            _ => current.is_some(),
                        } && !s.snap.session.transport.rolling
                            && s.punch.is_none();
                        row = row.child(
                            self.panel_tool(cx, op, title, false, move |v, _, _| {
                                if available {
                                    v.send(Action::Film(op));
                                }
                            })
                            .flex_1()
                            .opacity(if available {
                                1.
                            } else {
                                0.42
                            }),
                        );
                    }
                    panel = panel.child(row);
                }
            }
        }
        if p.regions {
            panel = panel
                .when(self.cinema(), |b| b.child(self.browser_bar(cx, p)))
                .child(self.browser_panel(cx, p));
        } else if s.cues.is_some() {
            panel = panel.child(self.dialogue(cx, s));
        }
        panel
    }
    pub(super) fn dialogue(&self, cx: &Context<Self>, s: &State) -> Div {
        let Some(c) = &s.cues else {
            return label(crate::tr("   В сессии нет реплик"), MUTED);
        };
        let rows = uniform_list(
            "lines",
            c.ids.len(),
            cx.processor(|v, range: std::ops::Range<usize>, _, cx| {
                let Some(s) = v.state.as_ref() else {
                    return Vec::new();
                };
                let Some(c) = s.cues.as_ref() else {
                    return Vec::new();
                };
                range
                    .filter(|&i| i < c.ids.len())
                    .map(|i| {
                        let (start, end, _) = c.bounds(i);
                        let line = c.row(i);
                        let colors = v.colors();
                        let modern = v.cinema();
                        let actor = colors.actor(&line.actor);
                        let on = (start..end).contains(&v.visible_head(v.display_sample));
                        stack()
                            .w_full()
                            .h(px(if modern { 58. } else { 47. }))
                            .border_b_1()
                            .border_color(rgb(if modern { colors.base } else { BLACK }))
                            .when(modern, |b| b.rounded(px(5.)).py_2().gap_1())
                            .px_2()
                            .pt(px(3.))
                            .bg(rgb(if modern {
                                if on {
                                    colors.hot()
                                } else if c.selected == Some(i) {
                                    colors.button
                                } else {
                                    colors.panel
                                }
                            } else if on {
                                0x3e6445
                            } else if c.selected == Some(i) {
                                0x665435
                            } else {
                                0x2d2e2f
                            }))
                            .child(
                                pack()
                                    .child(label(
                                        clock(start.max(0) as u64, s.model.rate),
                                        if modern { colors.sub } else { GOLD },
                                    ))
                                    .child(
                                        label(line.actor.clone(), if modern { actor } else { INK })
                                            .truncate()
                                            .ml_1(),
                                    ),
                            )
                            .child(
                                label(
                                    line.text.replace('\n', " "),
                                    if modern { colors.text } else { INK },
                                )
                                .when(modern, |b| b.text_size(px(13.)))
                                .truncate(),
                            )
                            .hover(move |b| {
                                b.bg(rgb(if modern { colors.button } else { 0x49525b }))
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    v.open_cue_menu(i, e.position);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    v.send(Action::Cue(i));
                                    cx.notify();
                                }),
                            )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();
        stack()
            .flex_1()
            .when(self.cinema(), |b| {
                b.px_2().child(
                    pack()
                        .h(px(36.))
                        .child(
                            label(
                                crate::i18n::message(
                                    "Реплики   ·   {}",
                                    &[format_args!("{}", c.ids.len())],
                                ),
                                self.colors().text,
                            )
                            .flex_1()
                            .pl_1(),
                        )
                        .child(self.panel_tool(
                            cx,
                            "cue-prefs",
                            crate::tr("Роли…"),
                            false,
                            |v, _, _| v.show_preferences(6),
                        )),
                )
            })
            .when(!self.cinema(), |b| {
                b.child(field(crate::i18n::message(
                    "Журнал реплик   ·   {}",
                    &[format_args!("{}", c.ids.len())],
                )))
            })
            .child(rows)
    }
    pub(super) fn cues_page(&self, cx: &Context<Self>, s: &State) -> Div {
        let mut page = div().flex().min_h_0().flex_1().gap(px(4.));
        if !s.music.scenes.is_empty() {
            let mut scenes = stack().flex_1().child(field(crate::tr("Сцены")));
            for &n in &s.music.scenes {
                let mut line = pack().h(px(56.)).px_2().child(
                    tool(
                        cx,
                        ("launch", n as usize),
                        format!("▶  {}", n + 1),
                        s.snap
                            .session
                            .transport
                            .analysis
                            .as_ref()
                            .is_some_and(|a| a.row == n),
                        move |v, _, _| v.send(Action::Scene(n)),
                    )
                    .h(px(40.))
                    .w(px(100.)),
                );
                for r in s.music.console.iter().filter(|r| !r.bus).take(10) {
                    line = line.child(
                        field(r.name.clone())
                            .h(px(40.))
                            .flex_1()
                            .bg(rgb(mixer::color(r))),
                    );
                }
                scenes = scenes.child(line);
            }
            page = page.child(scenes.child(tool(
                cx,
                "stop-scenes",
                crate::tr("■  Остановить сцены"),
                false,
                |v, _, _| v.send(Action::Scene(-1)),
            )));
        }
        if s.cues.is_some() || s.music.scenes.is_empty() {
            page = page.child(self.dialogue(cx, s));
        }
        page
    }
}
