use super::*;

impl Editor {
    pub(in crate::ui) fn cancel_gesture(&mut self) {
        if let Some(Gesture::Resize(_, _, before)) = self.gesture.take() {
            self.view.layout = before;
        }
    }

    pub(super) fn move_gesture(&mut self, pos: Point<Pixels>, w: &Window) {
        match &mut self.gesture {
            Some(Gesture::Resize(which, start, before)) => {
                let delta = if *which == Divider::Mixer {
                    pos.y - start.y
                } else {
                    pos.x - start.x
                };
                let size = w.viewport_size();
                self.view.layout =
                    before.resized(*which, delta.into(), size.width.into(), size.height.into());
            }
            Some(Gesture::Fader { y, height, db, .. }) => {
                *db = session::fader_db(pos.y.into(), *y, *height);
            }
            None => (),
        }
    }

    pub(super) fn end_gesture(&mut self, pos: Point<Pixels>, w: &Window) {
        self.move_gesture(pos, w);
        match self.gesture.take() {
            Some(Gesture::Resize(_, _, before)) if before != self.view.layout => self.save_layout(),
            Some(Gesture::Fader { track, db, .. }) if self.level(track) != db => {
                self.change(|edit| session::set_level(edit, track, db))
            }
            _ => (),
        }
    }

    pub(in crate::ui) fn level(&self, i: usize) -> i16 {
        if let Some(Gesture::Fader { track, db, .. }) = self.gesture
            && track == i
        {
            db
        } else {
            session::level(&self.p.edit, i)
        }
    }

    pub(super) fn adjust_fader(&mut self, i: usize, delta: i16) {
        self.track = i;
        let db = self.level(i) + delta;
        self.change(|e| session::set_level(e, i, db))
    }

    fn divider(&self, cx: &Context<Self>, which: Divider) -> Div {
        let active = matches!(self.gesture, Some(Gesture::Resize(current, ..)) if current == which);
        let bar = div()
            .flex_none()
            .bg(rgb(if active { MINT } else { 0x232527 }))
            .hover(|style| style.bg(rgb(0x75b5c5)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.gesture = Some(Gesture::Resize(which, e.position, v.view.layout));
                    cx.notify()
                }),
            );
        if which == Divider::Mixer {
            bar.h(px(6.)).cursor_row_resize()
        } else {
            bar.w(px(6.)).cursor_col_resize()
        }
    }

    pub(super) fn layout_buttons(&self, cx: &Context<Self>) -> Div {
        let mut tools = row().gap(px(2.));
        for (mode, title) in [
            (Mode::Editor, crate::tr("Редактор  F3")),
            (Mode::Mixer, crate::tr("Микшер  F4")),
            (Mode::Split, crate::tr("Редактор + микшер  F5")),
        ] {
            tools = tools.child(
                btn(
                    cx,
                    mode.id(),
                    title,
                    self.view.panel == mode.id(),
                    move |v, _| v.workspace(mode),
                )
                .text_size(px(12.)),
            );
        }
        tools
    }

    pub(super) fn dock_buttons(&self, cx: &Context<Self>) -> Div {
        let layout = self.view.layout;
        let mut tools = row().gap(px(3.));
        if self.has_editor() {
            tools = tools
                .child(btn(
                    cx,
                    "inspector",
                    crate::tr("Полоса"),
                    layout.inspector,
                    |v, _| {
                        v.view.layout.inspector = !v.view.layout.inspector;
                        v.save_layout()
                    },
                ))
                .child(btn(
                    cx,
                    "list",
                    crate::tr("Регионы"),
                    layout.regions,
                    |v, _| {
                        v.view.layout.regions = !v.view.layout.regions;
                        v.searching = false;
                        v.save_layout()
                    },
                ))
                .when(layout.regions, |s| {
                    s.child(btn(
                        cx,
                        "side",
                        if layout.regions_left {
                            crate::tr("Список →")
                        } else {
                            crate::tr("← Список")
                        },
                        false,
                        |v, _| {
                            v.view.layout.regions_left = !v.view.layout.regions_left;
                            v.save_layout()
                        },
                    ))
                })
                .when(self.view.panel == "split", |s| {
                    s.child(btn(
                        cx,
                        "dock",
                        if layout.mixer_top {
                            crate::tr("Микшер ↓")
                        } else {
                            crate::tr("Микшер ↑")
                        },
                        false,
                        |v, _| {
                            v.view.layout.mixer_top = !v.view.layout.mixer_top;
                            v.save_layout()
                        },
                    ))
                });
        }
        tools.child(btn(
            cx,
            "default-layout",
            crate::tr("Сброс вида"),
            false,
            |v, _| {
                v.clear_interaction();
                v.view.reset(layout::config_path(), &mut v.status);
            },
        ))
    }

    pub(super) fn output_name(&self) -> &str {
        if self.device.is_some() {
            &self.backend
        } else {
            crate::tr("Без звука")
        }
    }

    pub(super) fn route_state(&self, i: usize) -> String {
        let state = session::signal(&self.p.edit, i);
        crate::i18n::message(
            "{state}  ·  {:+} дБ",
            &[format_args!("{state}"), format_args!("{:+}", self.level(i))],
        )
    }

    fn dock_mixer(&self, cx: &Context<Self>, height: u16) -> Div {
        let p = &self.p.edit.pattern;
        let compact = height < 420;
        let mut flow = panel().flex_1().min_w_0().p_2().gap(px(4.));
        for (i, source) in [
            format!("PCM  ·  {}", self.name),
            crate::i18n::message(
                "MIDI  ·  {} нот  →  Синтезатор",
                &[format_args!("{}", p.notes.len())],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            flow = flow.child(
                row()
                    .gap_1()
                    .child(label(source, TEXT, 12.).truncate().flex_1())
                    .child(
                        label(
                            self.route_state(i),
                            if p.audible(i) { MINT } else { FAINT },
                            12.,
                        )
                        .flex_none(),
                    )
                    .child(label(crate::tr("→  Мастер"), TEXT, 12.).flex_none()),
            )
        }
        let cue = self.target();
        let (text, next) = if self.playing() {
            session::playback_cues(&self.p.cues, self.pos())
        } else {
            (
                cue.text.clone(),
                self.p
                    .cues
                    .get(self.selected + 1)
                    .filter(|_| self.range.is_none()),
            )
        };
        flow = flow
            .child(
                row()
                    .gap_1()
                    .child(label(crate::tr("Аудио"), FAINT, 12.))
                    .children([Param::Gain, Param::Drive].into_iter().map(|param| {
                        let i = param as usize;
                        btn(
                            cx,
                            ("dock-insert", i),
                            crate::i18n::message(
                                "{} · {:+} дБ",
                                &[
                                    format_args!("{}", self.p.edit.labels[i]),
                                    format_args!("{:+}", self.p.edit.local_db(cue, param)),
                                ],
                            ),
                            self.track == 0 && self.param == param,
                            move |v, _| v.act(Action::Focus(param)),
                        )
                        .flex_1()
                        .overflow_hidden()
                        .text_size(px(12.))
                    }))
                    .child(button(
                        cx,
                        "dock-bypass",
                        crate::tr("Обход"),
                        self.p.edit.bypass,
                        Action::Bypass,
                    )),
            )
            .child(
                label(
                    crate::i18n::message(
                        "Мастер  {:+} дБ   →   {}   ·   {} Гц",
                        &[
                            format_args!("{:+}", self.level(2)),
                            format_args!("{}", self.output_name()),
                            format_args!("{}", self.p.rate),
                        ],
                    ),
                    TEXT,
                    12.,
                )
                .truncate(),
            )
            .child(div().flex_1())
            .child(
                label(
                    text.replace('\n', " "),
                    MINT,
                    if height > 240 { 19. } else { 15. },
                )
                .line_clamp(if height > 240 { 3 } else { 1 }),
            )
            .when_some(next, |s, next| {
                s.child(
                    label(
                        crate::i18n::message(
                            "Далее    {}    {}",
                            &[
                                format_args!("{}", stamp(next.start, self.p.rate)),
                                format_args!("{}", next.text.replace('\n', " ")),
                            ],
                        ),
                        FAINT,
                        12.,
                    )
                    .truncate(),
                )
            });
        div()
            .flex()
            .flex_row()
            .gap(px(3.))
            .flex_none()
            .h(px(height.into()))
            .child(self.strip(cx, 0, compact))
            .child(self.strip(cx, 1, compact))
            .child(div().flex().flex_1().min_w_0().child(flow).when_some(
                self.video.as_ref(),
                |s, video| {
                    let screen = div()
                        .id("dock-video")
                        .w(relative(0.30))
                        .flex_none()
                        .bg(rgb(0x101010))
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.show("video");
                            cx.notify()
                        }))
                        .when_some(video.img.as_ref(), |view, frame| {
                            view.child(
                                img(frame.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            )
                        });
                    s.child(screen)
                },
            ))
            .child(self.strip(cx, 2, compact))
    }

    pub(super) fn main_view(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let size = w.viewport_size();
        let layout = self
            .view
            .layout
            .fitted(size.width.into(), size.height.into());
        let container = div().flex().flex_row().flex_1().min_h_0().min_w_0();
        let stack = || div().flex().flex_col().flex_1().min_w_0().min_h_0();
        match self.view.panel.as_str() {
            "piano" | "sequencer" => container
                .gap_2()
                .child(self.strip(cx, 1, false))
                .child(self.music(cx, self.view.panel == "sequencer")),
            "video" => container
                .gap_2()
                .child(self.video_panel(cx))
                .child(self.sidebar(cx, 226)),
            "samples" => container
                .gap_2()
                .child(self.library(cx))
                .child(self.sidebar(cx, 226)),
            "mixer" => container
                .child(self.route_list(cx, layout.routes))
                .child(self.divider(cx, Divider::Routes))
                .child(self.strip(cx, 0, false))
                .child(self.strip(cx, 1, false))
                .child(
                    stack()
                        .mx(px(3.))
                        .gap(px(3.))
                        .child(self.timeline(cx))
                        .child(self.chain(cx)),
                )
                .child(self.strip(cx, 2, false)),
            _ => {
                let editor = div()
                    .flex()
                    .flex_row()
                    .min_h_0()
                    .min_w_0()
                    .flex_1()
                    .when(layout.regions && layout.regions_left, |s| {
                        s.child(self.sidebar(cx, layout.list))
                            .child(self.divider(cx, Divider::Regions))
                    })
                    .child(self.arrangement(cx, layout.editor_width(size.width.into())))
                    .when(layout.regions && !layout.regions_left, |s| {
                        s.child(self.divider(cx, Divider::Regions))
                            .child(self.sidebar(cx, layout.list))
                    });
                let body = if self.view.panel == "split" {
                    let mixer = self.dock_mixer(cx, layout.mixer);
                    let handle = self.divider(cx, Divider::Mixer);
                    if layout.mixer_top {
                        stack().child(mixer).child(handle).child(editor)
                    } else {
                        stack().child(editor).child(handle).child(mixer)
                    }
                } else {
                    editor
                };
                container
                    .when(layout.inspector, |s| {
                        s.child(
                            div()
                                .id("channel-inspector")
                                .flex()
                                .flex_none()
                                .w(px(layout.strip.into()))
                                .child(self.strip(cx, self.track, false).w_full()),
                        )
                        .child(self.divider(cx, Divider::Strip))
                    })
                    .child(body)
            }
        }
    }
}
