mod arrangement;
mod workspace;
use super::*;
use arrangement::transfer;
use daw_lab_core::{ardour, midi::Note};
use serde_json::json;
use std::io::Write;
fn btn(
    cx: &Context<Editor>,
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    on: bool,
    f: impl Fn(&mut Editor, &mut Window) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .h(px(25.))
        .border_1()
        .border_color(rgb(0x111111))
        .px_2()
        .rounded_sm()
        .bg(rgb(if on { MINT } else { BAR }))
        .text_color(rgb(if on { BASE } else { TEXT }))
        .text_size(px(13.))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(if on { 0xa5df9c } else { 0x56595d })))
        .on_click(cx.listener(move |v, _, w, cx| {
            f(v, w);
            cx.notify()
        }))
        .child(title.into())
}
fn fresh(ext: &str) -> String {
    let n = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("DAW-{n}.{ext}")
}
fn keyname(note: u8) -> String {
    let name = [
        "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
    ][note as usize % 12];
    let octave = note / 12 - 1;
    format!("{name}{octave}")
}
impl Editor {
    fn write_midi(&mut self) {
        let name = fresh("mid");
        let save = || -> media::Result<()> {
            let bytes = self.p.edit.pattern.smf()?;
            std::fs::File::create_new(self.out.join(&name))?.write_all(&bytes)?;
            Ok(())
        };
        self.status = save().map(|_| name).unwrap_or_else(|e| e.to_string());
    }
    fn pattern_grid(&self, cx: &Context<Self>, drums: bool, small: bool) -> Div {
        let p = &self.p.edit.pattern;
        let notes: Vec<u8> = if drums {
            vec![46, 42, 38, 36]
        } else if small {
            vec![70, 67, 65, 63, 62, 60]
        } else {
            (self.octave..=self.octave + 12).rev().collect()
        };
        let active = p.step(self.pos(), self.p.rate);
        let mut head = row()
            .gap_1()
            .h(px(19.))
            .child(label(if drums { "GM / 10" } else { "MIDI / 1" }, FAINT, 11.).w(px(73.)));
        for i in 0..16 {
            head = head.child(
                label(
                    if i % 4 == 0 {
                        format!("{} • 1", i / 4 + 1)
                    } else {
                        format!("{}", i % 4 + 1)
                    },
                    if i == active { MINT } else { FAINT },
                    11.,
                )
                .text_center()
                .flex_1(),
            )
        }
        let mut view = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(2.))
            .child(head);
        for note in notes {
            let name = if drums {
                match note {
                    36 => "Kick",
                    38 => "Snare",
                    42 => "HH closed",
                    _ => "HH open",
                }
                .into()
            } else {
                keyname(note)
            };
            let black = matches!(note % 12, 1 | 3 | 6 | 8 | 10);
            let mut line = row().gap_1().flex_1().min_h_0().child(
                label(
                    name,
                    if drums || black { TEXT } else { BASE },
                    if small { 10. } else { 12. },
                )
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .w(px(73.))
                .bg(rgb(if drums {
                    BAR
                } else if black {
                    BASE
                } else {
                    0xced1d2
                })),
            );
            for step in 0..16 {
                let set = p.notes.contains(&Note { step, note });
                let mut color = if black { 0x323539 } else { 0x393d41 };
                if step / 4 % 2 != 0 {
                    color += 0x080808
                }
                if step == active {
                    color = 0x465964
                }
                if set {
                    color = if drums { MINT } else { 0x75b5c5 }
                }
                let key = usize::from(note) * 16 + usize::from(step);
                line = line.child(
                    div()
                        .id(("cell", key))
                        .flex_1()
                        .h_full()
                        .bg(rgb(color))
                        .rounded_sm()
                        .cursor_pointer()
                        .when(step == active, |d| {
                            d.border_b_2().border_color(rgb(0x71e0fb))
                        })
                        .hover(|s| s.bg(rgb(0xf7c584)))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.change(|e| e.pattern.toggle(step, note));
                            cx.notify()
                        })),
                )
            }
            view = view.child(line);
        }
        view
    }
    fn music(&self, cx: &Context<Self>, drums: bool) -> Div {
        let p = &self.p.edit.pattern;
        let head = row()
            .justify_between()
            .child(label(
                if drums {
                    crate::tr("Пошаговый секвенсор")
                } else {
                    "Piano Roll"
                },
                TEXT,
                18.,
            ))
            .child(label(
                crate::i18n::message(
                    "1 такт   /   4⁄4   /   1⁄16    ·    {} нот",
                    &[format_args!("{}", p.notes.len())],
                ),
                FAINT,
                13.,
            ))
            .when(!drums, |s| {
                s.child(
                    row()
                        .child(btn(cx, "octdown", "−8", false, |v, _| {
                            v.octave = v.octave.saturating_sub(12).max(36)
                        }))
                        .child(label(keyname(self.octave), TEXT, 14.))
                        .child(btn(cx, "octup", "+8", false, |v, _| {
                            v.octave = (v.octave + 12).min(72)
                        })),
                )
            })
            .child(btn(
                cx,
                "midi-export",
                crate::tr("Экспорт MIDI"),
                false,
                |v, _| v.write_midi(),
            ));
        panel()
            .flex_1()
            .min_w_0()
            .p_3()
            .gap_2()
            .child(head)
            .child(self.pattern_grid(cx, drums, false))
            .child(label(
                crate::tr("Щелчок ставит или снимает ноту. Паттерн повторяется до конца проекта."),
                FAINT,
                13.,
            ))
            .when(drums, |s| s.child(self.pattern_grid(cx, false, true)))
    }
    fn strip(&self, cx: &Context<Self>, i: usize, compact: bool) -> Div {
        let p = &self.p.edit.pattern;
        let (name, color) = [
            (crate::tr("Аудио 1"), 0xab6361),
            ("MIDI 1", 0x899f73),
            (crate::tr("Мастер"), 0x8292a8),
        ][i];
        let db = self.level(i);
        let top = 1. - ardour::db_to_slider(db as f32);
        let bounds = Rc::new(Cell::new((0f32, 1f32)));
        let geo = bounds.clone();
        let taper = canvas(
            move |b, _, _| geo.set((b.origin.y.into(), b.size.height.into())),
            move |b, _, w, _| {
                let h = f32::from(b.size.height);
                let width = f32::from(b.size.width);
                let mut r = |x, y, wid, ht, c| {
                    w.paint_quad(fill(
                        Bounds::new(b.origin + point(px(x), px(y)), size(px(wid), px(ht))),
                        rgb(c),
                    ))
                };
                r(width * 0.5 - 11., 5., 22., h - 10., 0x161618);
                for db in [-48, -30, -18, -12, -6, -3, 0, 3, 6] {
                    let y = 6. + (h - 12.) * (1. - ardour::db_to_slider(db as f32));
                    r(4., y, width - 8., 1., if db == 0 { MINT } else { 0x505357 });
                }
                let y = 6. + top * (h - 12.);
                r(width * 0.5 - 19., y - 6., 38., 12., color);
                r(width * 0.5 - 19., y, 38., 1., 0x222222);
            },
        )
        .size_full();
        let fader = div()
            .flex_1()
            .bg(rgb(0x202124))
            .cursor_pointer()
            .child(taper)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    let (y, h) = bounds.get();
                    v.track = i;
                    v.gesture = Some(Gesture::Fader {
                        track: i,
                        y,
                        height: h,
                        db,
                    });
                    v.move_gesture(e.position, w);
                    cx.notify()
                }),
            );
        let delta = move |n: i16| move |v: &mut Editor, _: &mut Window| v.adjust_fader(i, n);
        let mut inserts = div()
            .flex()
            .flex_col()
            .bg(rgb(0x101010))
            .h(relative(0.42))
            .min_h(px(150.))
            .gap(px(4.))
            .p(px(2.));
        if !compact && i == 0 {
            for (slot, param) in [(0, Param::Gain), (1, Param::Drive)] {
                let db = self.p.edit.local_db(self.target(), param);
                let bypass = self.p.edit.bypass;
                let enabled = if bypass { 0x4a4b4c } else { 0x4c603b };
                let tag = if bypass { "○" } else { "●" };
                inserts = inserts
                    .child(
                        btn(
                            cx,
                            ("plugin", slot),
                            format!("{}  {}", tag, self.p.edit.labels[slot]),
                            false,
                            move |v, _| v.act(Action::Focus(param)),
                        )
                        .justify_start()
                        .overflow_hidden()
                        .px_1()
                        .h(px(22.))
                        .text_size(px(11.))
                        .bg(rgb(enabled))
                        .when(self.param == param, |b| b.border_color(rgb(0xb9c884))),
                    )
                    .child(transfer(param, if bypass { 0 } else { db }));
            }
        } else if !compact && i == 1 {
            inserts = inserts
                .child(
                    btn(
                        cx,
                        "instrument",
                        crate::tr("●  Синтезатор"),
                        false,
                        |v, _| {
                            v.track = 1;
                            v.show("piano")
                        },
                    )
                    .h(px(23.))
                    .text_size(px(11.))
                    .bg(rgb(0x475f36)),
                )
                .child(
                    label(
                        crate::i18n::message(
                            "{} нот  ·  1/16",
                            &[format_args!("{}", p.notes.len())],
                        ),
                        FAINT,
                        11.,
                    )
                    .text_center(),
                )
        }
        inserts = inserts.child(
            label("●  Fader", TEXT, 11.)
                .bg(rgb(0x42587a))
                .h(px(20.))
                .px_1()
                .flex()
                .items_center(),
        );
        panel()
            .p(px(3.))
            .gap(px(4.))
            .w(px(118.))
            .flex_none()
            .border_1()
            .border_color(rgb(if i == self.track { 0xa84843 } else { 0x151515 }))
            .child(
                btn(cx, ("channel", i), name, false, move |v, _| v.track = i)
                    .border_t_4()
                    .border_color(rgb(color))
                    .bg(rgb(if self.track == i { 0x793e3f } else { BAR }))
                    .h(px(23.))
                    .text_size(px(12.)),
            )
            .when(!compact, |s| {
                s.child(
                    label(
                        ["PCM  ·  1", "MIDI  ·  1", crate::tr("Аудио + MIDI")][i],
                        FAINT,
                        11.,
                    )
                    .text_center(),
                )
                .child(inserts)
            })
            .child(if i < 2 {
                row()
                    .gap(px(2.))
                    .justify_between()
                    .child(
                        btn(
                            cx,
                            ("mute", i),
                            crate::tr("Молча"),
                            false,
                            move |v, _| {
                                v.track = i;
                                v.change(|e| e.pattern.muted[i] = !e.pattern.muted[i])
                            },
                        )
                        .text_size(px(11.))
                        .px_1()
                        .flex_1()
                        .when(p.muted[i], |s| s.bg(rgb(0xe0c91c)).text_color(rgb(BASE))),
                    )
                    .child(
                        btn(
                            cx,
                            ("solo", i),
                            crate::tr("Соло"),
                            p.solo[i],
                            move |v, _| {
                                v.track = i;
                                v.change(|e| e.pattern.solo[i] = !e.pattern.solo[i])
                            },
                        )
                        .px_1()
                        .text_size(px(11.))
                        .flex_1(),
                    )
            } else {
                row().child(
                    btn(
                        cx,
                        "unity",
                        crate::tr("Сброс · 0 дБ"),
                        false,
                        |v, _| {
                            v.track = 2;
                            v.change(|e| e.output_db = 0)
                        },
                    )
                    .text_size(px(11.))
                    .flex_1(),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .gap(px(2.))
                    .min_h(px(if compact { 54. } else { 70. }))
                    .child(fader)
                    .child(
                        div().w(px(31.)).my(px(6.)).relative().children(
                            [6, 0, -6, -12, -24, -48]
                                .into_iter()
                                .filter(move |n| !compact || matches!(n, 6 | 0 | -12 | -48))
                                .map(|n| {
                                    label(format!("{n:+}"), if n == 0 { MINT } else { FAINT }, 10.)
                                        .absolute()
                                        .top(relative(1. - ardour::db_to_slider(n as f32)))
                                        .mt(px(-6.))
                                }),
                        ),
                    ),
            )
            .child(
                row()
                    .gap(px(1.))
                    .justify_between()
                    .child(btn(cx, ("fdn", i), "−", false, delta(-1)))
                    .child(label(
                        crate::i18n::message("{db:+} дБ", &[format_args!("{db:+}")]),
                        TEXT,
                        11.,
                    ))
                    .child(btn(cx, ("fup", i), "+", false, delta(1))),
            )
            .child(
                label(
                    if i == 2 {
                        self.output_name()
                    } else if !p.audible(i) {
                        crate::tr("Отключено")
                    } else {
                        crate::tr("→ Мастер")
                    },
                    FAINT,
                    12.,
                )
                .text_center(),
            )
    }
    fn library(&self, cx: &Context<Self>) -> Div {
        let mut body = div().id("library").overflow_y_scroll().flex_1();
        for (i, p) in self.samples.iter().take(500).enumerate() {
            let path = p.clone();
            body = body.child(
                row()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(BAR))
                    .py_2()
                    .child(
                        label(
                            p.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string(),
                            TEXT,
                            14.,
                        )
                        .truncate(),
                    )
                    .child(btn(
                        cx,
                        ("sample", i),
                        crate::tr("Открыть в новом окне"),
                        false,
                        move |v, _| {
                            let run = || -> media::Result<_> {
                                Ok(std::process::Command::new(std::env::current_exe()?)
                                    .arg("--wav")
                                    .arg(&path)
                                    .arg("--out")
                                    .arg(&v.out)
                                    .arg("--backend")
                                    .arg(&v.backend)
                                    .stdin(std::process::Stdio::null())
                                    .stdout(std::process::Stdio::null())
                                    .spawn()?)
                            };
                            match run() {
                                Ok(mut child) => {
                                    std::thread::spawn(move || {
                                        let _ = child.wait();
                                    });
                                    v.status = crate::tr("Открывается отдельный проект…").into()
                                }
                                Err(e) => v.status = e.to_string(),
                            }
                        },
                    )),
            );
        }
        panel().flex_1().p_3().gap_3().child(label(crate::i18n::message("Библиотека сэмплов    ·    {} WAV", &[format_args!("{}",self.samples.len())]),TEXT,18.))
     .child(label(crate::tr("Выбор каталога при запуске через --samples DIR. Первые 500 файлов, до 180 с каждый."),FAINT,13.)).child(body)
    }
    fn video_panel(&self, cx: &Context<Self>) -> Div {
        let Some(video) = &self.video else {
            return panel()
                .flex_1()
                .justify_center()
                .items_center()
                .gap_3()
                .child(label(
                    crate::tr("Видеомонитор    /    FilmCraft"),
                    TEXT,
                    20.,
                ))
                .child(label(
                    crate::tr("Укажи --video с файлом видео или проектом .fcproj при запуске"),
                    FAINT,
                    14.,
                ))
                .child(label("bin/daw-lab --video examples/grid.mp4", MINT, 16.));
        };
        let info = &video.info;
        let mut edits = row().gap_1();
        for (id, title, op, edge) in [
            ("split", crate::tr("Разрез"), "split", ""),
            ("in", crate::tr("Начало здесь"), "trim", "in"),
            ("out", crate::tr("Конец здесь"), "trim", "out"),
            ("undo-f", "↶", "undo", ""),
            ("redo-f", "↷", "redo", ""),
            ("save-f", crate::tr("Сохранить .fcproj"), "save", ""),
            ("mp4", crate::tr("MP4 · оригинал"), "mp4", ""),
            ("mix-video", crate::tr("MP4 · микс"), "mix", ""),
        ] {
            edits = edits.child(btn(cx, id, title, false, move |v, _| {
                if v.playing() {
                    v.act(Action::Play)
                }
                let mut cmd = json!({"op":op,"frame":v.pos(),"rate":v.p.rate,"edge":edge});
                if matches!(op, "save" | "mp4" | "mix") {
                    cmd["path"] =
                        json!(
                            v.out
                                .join(fresh(if op == "save" { "fcproj" } else { "mp4" }))
                        )
                }
                if let Some(video) = &mut v.video {
                    let audio = if op == "mix" {
                        if v.pending {
                            v.status = crate::tr("Дождись пересчёта звука").into();
                            return;
                        }
                        if video.info["seconds"].as_f64().unwrap_or(0.)
                            > v.p.frames as f64 / v.p.rate as f64 + 0.001
                        {
                            v.status =
                                crate::tr("Микс короче видеоряда. Подготовь WAV на всю длину")
                                    .into();
                            return;
                        }
                        Some((v.render.samples.clone(), v.p.rate, v.p.edit.output_db))
                    } else {
                        None
                    };
                    v.status = video.edit(cmd, audio)
                }
            }))
        }
        let mut screen = div()
            .flex()
            .flex_1()
            .min_h_0()
            .bg(rgb(0x101010))
            .justify_center()
            .items_center()
            .overflow_hidden();
        if let Some(frame) = &video.img {
            screen = screen.child(
                img(frame.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            )
        }
        let sub = self
            .p
            .cues
            .iter()
            .filter(|c| c.contains(self.pos()))
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("   /   ");
        let line = crate::i18n::message(
            "FilmCraft     {} × {}    ·    {:.3} fps    ·    {:.3} с    ·    клипов {}",
            &[
                format_args!("{}", info["width"]),
                format_args!("{}", info["height"]),
                format_args!("{:.3}", info["fps"].as_f64().unwrap_or(0.)),
                format_args!("{:.3}", info["seconds"].as_f64().unwrap_or(0.)),
                format_args!("{}", info["video"].as_array().map_or(0, Vec::len)),
            ],
        );
        panel().flex_1().min_w_0().p_2().gap_2().child(row().justify_between().child(label(line,TEXT,14.)).child(label(if video.busy{crate::tr("Обработка…")}else{crate::tr("Готово")},MINT,12.)))
    .child(screen).child(label(sub.replace('\n'," "),TEXT,14.).truncate().text_center()).child(edits)
    .child(label(crate::tr("Оригинал — звук секвенции. Микс — мастер DAW от нуля. Звук для прослушивания загружается при открытии."),FAINT,12.).truncate())
    .child(div().h(px(124.)).flex().flex_col().flex_none().child(self.wave(cx)))
    }
    fn timeline(&self, cx: &Context<Self>) -> Div {
        let cue = self.target();
        let sel = if self.range.is_some() {
            crate::tr("Выделение").into()
        } else {
            crate::i18n::message("Регион {:02}", &[format_args!("{:02}", self.selected + 1)])
        };
        let text = if self.playing() {
            session::playback_cues(&self.p.cues, self.pos()).0
        } else {
            cue.text.clone()
        };
        panel()
            .p_2()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(
                row()
                    .child(label(sel, MINT, 13.))
                    .child(label(
                        format!(
                            "{} — {}",
                            stamp(cue.start, self.p.rate),
                            stamp(cue.end, self.p.rate)
                        ),
                        FAINT,
                        13.,
                    ))
                    .child(
                        label(text.replace('\n', " "), TEXT, 14.)
                            .truncate()
                            .flex_1()
                            .text_right(),
                    ),
            )
            .child(
                row()
                    .justify_between()
                    .child(label(stamp(self.origin as u64, self.p.rate), FAINT, 11.))
                    .child(label(crate::tr("Сумма до мастера   /   MONO"), FAINT, 11.))
                    .child(label(
                        stamp((self.origin + self.frame_width()) as u64, self.p.rate),
                        FAINT,
                        11.,
                    )),
            )
            .child(self.wave(cx))
            .child(
                row()
                    .justify_between()
                    .child(label(
                        if self.param == Param::Gain {
                            crate::tr("Усиление  ·  дБ")
                        } else {
                            crate::tr("Насыщение  ·  дБ")
                        },
                        AMBER,
                        12.,
                    ))
                    .child(label(
                        crate::tr("Выдели диапазон мышью, затем измени уровень"),
                        FAINT,
                        12.,
                    )),
            )
    }
}
impl Render for Editor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.process(w);
        use self::Action::*;
        let title = row()
            .h(px(34.))
            .flex_none()
            .child(
                row()
                    .flex_1()
                    .overflow_hidden()
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |e, w, _| {
                        if e.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    })
                    .child(
                        label("Radour", MINT, 16.)
                            .font_weight(FontWeight::BOLD)
                            .flex_none(),
                    )
                    .when(w.viewport_size().width >= px(1240.), |s| {
                        s.child(label(crate::tr("на основе Ardour 9.8"), FAINT, 12.).flex_none())
                    })
                    .child(label(format!("   /    {}", self.name), TEXT, 13.).truncate()),
            )
            .child(self.layout_buttons(cx))
            .child(button(cx, "undo", "↶", false, Undo))
            .child(button(cx, "redo", "↷", false, Redo))
            .child(button(
                cx,
                "save",
                if w.viewport_size().width < px(1180.) {
                    crate::tr("Сохранить")
                } else {
                    crate::tr("Сохранить аудиопроект")
                },
                false,
                Save(false),
            ))
            .child(button(
                cx,
                "export",
                crate::tr("Экспорт WAV"),
                false,
                Save(true),
            ))
            .child(btn(cx, "min", "—", false, |_, w| w.minimize_window()))
            .child(btn(cx, "max", "□", false, |_, w| w.zoom_window()))
            .child(btn(cx, "close", "×", false, |_, w| w.remove_window()));
        let bpm = |delta: i16| {
            move |v: &mut Editor, _: &mut Window| {
                v.change(|e| e.pattern.bpm = (e.pattern.bpm as i16 + delta).clamp(40, 240) as u16)
            }
        };
        let pattern = &self.p.edit.pattern;
        let ticks =
            (self.pos() as u128 * pattern.bpm as u128 * 1920 / (60 * self.p.rate as u128)) as u64;
        let musical = format!(
            "{:03}|{:02}|{:04}",
            ticks / 7680 + 1,
            ticks / 1920 % 4 + 1,
            ticks % 1920
        );
        let clock = |text: String| {
            label(text, 0x89d535, 17.)
                .font_family("DejaVu Sans Mono")
                .px_2()
                .bg(rgb(0x101010))
                .h(px(25.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
        };
        let tab = |id: &'static str, t: &'static str| {
            btn(cx, id, t, false, move |v, _| v.show(id))
                .text_size(px(12.))
                .w(px(88.))
                .when(self.view.panel == id, |s| {
                    s.border_2().border_color(rgb(0x5dcc6b))
                })
        };
        let stack = || div().flex().flex_col().gap(px(3.)).flex_none();
        let mut overview = div()
            .flex_1()
            .min_w_0()
            .h(px(54.))
            .relative()
            .bg(rgb(0x101010))
            .overflow_hidden();
        let mut last = -1.;
        for c in &self.p.cues {
            let x = c.start as f32 / self.p.frames as f32;
            if x - last > 0.08 {
                overview = overview.child(
                    div()
                        .absolute()
                        .left(relative(x))
                        .top(px(3.))
                        .h(px(12.))
                        .w(px(5.))
                        .bg(rgb(0x46aa57)),
                );
                last = x
            }
        }
        let x = self.pos() as f32 / self.p.frames as f32;
        overview = overview
            .child(
                div()
                    .absolute()
                    .left(relative(x))
                    .w(px(1.))
                    .h_full()
                    .bg(rgb(0xe83a49)),
            )
            .child(
                row()
                    .justify_between()
                    .absolute()
                    .bottom(px(1.))
                    .w_full()
                    .px_1()
                    .child(label(crate::tr("Начало"), FAINT, 10.))
                    .child(label(stamp(self.p.frames, self.p.rate), FAINT, 10.)),
            );
        let tr = row()
            .bg(rgb(PANEL))
            .gap_1()
            .p(px(3.))
            .flex_none()
            .child(
                stack()
                    .child(
                        row()
                            .gap(px(2.))
                            .child(button(cx, "prev", "◀", false, Step(-1)))
                            .child(button(cx, "next", "▶|", false, Step(1)))
                            .child(button(cx, "restart", "↺", false, SeekStart))
                            .child(button(
                                cx,
                                "play",
                                if self.playing() { "Ⅱ" } else { "▶" },
                                self.playing(),
                                Play,
                            ))
                            .child(btn(cx, "stop", "■", !self.playing(), |v, _| {
                                if v.playing() {
                                    v.act(Play)
                                }
                                v.t.seek(0)
                            })),
                    )
                    .child(
                        row()
                            .gap(px(2.))
                            .child(button(cx, "loop", crate::tr("Петля"), self.looping, Loop))
                            .child(button(
                                cx,
                                "zoom",
                                crate::tr("Следить · 8 с"),
                                self.zoom,
                                Zoom,
                            )),
                    ),
            )
            .child(
                stack().child(clock(musical)).child(
                    row()
                        .gap(px(2.))
                        .justify_between()
                        .child(btn(cx, "less", "−", false, bpm(-1)))
                        .child(label(format!("{} BPM", pattern.bpm), TEXT, 12.))
                        .child(btn(cx, "more", "+", false, bpm(1))),
                ),
            )
            .child(
                stack().child(clock(stamp(self.pos(), self.p.rate))).child(
                    label(
                        if self.playing() {
                            crate::tr("▶    Играет    ·    4/4")
                        } else {
                            crate::tr("■    Стоп    ·    4/4")
                        },
                        TEXT,
                        12.,
                    )
                    .h(px(24.))
                    .text_center()
                    .pt_1(),
                ),
            )
            .child(overview)
            .child(
                stack()
                    .child(tab("samples", crate::tr("Сэмплы")))
                    .child(tab("video", crate::tr("Видео"))),
            )
            .child(
                stack()
                    .child(tab("piano", "Piano Roll"))
                    .child(tab("sequencer", crate::tr("Секвенсор"))),
            );
        let caption = if self.view.panel == "editor" && self.playing() {
            session::playback_cues(&self.p.cues, self.pos()).0
        } else {
            self.target().text.clone()
        };
        let tabs = row()
            .justify_between()
            .gap_1()
            .px_1()
            .bg(rgb(PANEL))
            .h(px(28.))
            .flex_none()
            .child(
                row()
                    .gap_1()
                    .child(self.dock_buttons(cx))
                    .child(button(
                        cx,
                        "quick-search",
                        crate::tr("Поиск   /"),
                        false,
                        Find,
                    ))
                    .child(label(crate::tr("Выделение"), FAINT, 12.))
                    .child(label(
                        format!(
                            "{}  —  {}",
                            stamp(self.target().start, self.p.rate),
                            stamp(self.target().end, self.p.rate)
                        ),
                        TEXT,
                        12.,
                    )),
            )
            .child(
                label(caption.replace('\n', "  "), TEXT, 12.)
                    .truncate()
                    .flex_1()
                    .text_right(),
            )
            .child(
                label(
                    if self.pending {
                        crate::tr("  Расчёт…")
                    } else if self.render.hit {
                        crate::tr("  Из кэша")
                    } else {
                        crate::tr("  В памяти")
                    },
                    FAINT,
                    11.,
                )
                .flex_none(),
            );
        let errors = self.t.errors.load(Acquire);
        let message = match self.gesture {
            Some(Gesture::Fader { db, .. }) => crate::i18n::message(
                "Фейдер  {db:+} дБ    ·    Отпусти для применения    ·    Esc отменяет",
                &[format_args!("{db:+}")],
            ),
            Some(Gesture::Resize(which, _, _)) => {
                let window = w.viewport_size();
                let fit = self
                    .view
                    .layout
                    .fitted(window.width.into(), window.height.into());
                let pixels = match which {
                    Divider::Strip => fit.strip,
                    Divider::Regions => fit.list,
                    Divider::Mixer => fit.mixer,
                    Divider::Routes => fit.routes,
                };
                crate::i18n::message(
                    "Размер  {pixels} px    ·    Отпусти для сохранения    ·    Esc отменяет",
                    &[format_args!("{pixels}")],
                )
            }
            None => self.status.clone(),
        };
        let status = row()
            .h(px(20.))
            .flex_none()
            .child(
                label(
                    crate::i18n::message(
                        "{}    ·    {} Гц    ·    ошибок {}",
                        &[
                            format_args!(
                                "{}",
                                if self.device.is_none() {
                                    crate::tr("Без звука")
                                } else {
                                    &self.backend
                                }
                            ),
                            format_args!("{}", self.p.rate),
                            format_args!("{}", errors),
                        ],
                    ),
                    if self.device.is_none() || errors > 0 {
                        AMBER
                    } else {
                        0x8dd3af
                    },
                    12.,
                )
                .flex_none(),
            )
            .child(label(message, FAINT, 12.).truncate().flex_1().text_right())
            .child(
                label("◢", FAINT, 14.).on_mouse_down(MouseButton::Left, |_, w, _| {
                    w.start_window_resize(ResizeEdge::BottomRight)
                }),
            );
        let viewport = w.viewport_size();
        let (width, height) = layout::content_size(viewport.width.into(), viewport.height.into());
        let content = div()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .font_family("DejaVu Sans")
            .p(px(3.))
            .gap(px(2.))
            .child(title)
            .child(tr)
            .child(tabs)
            .child(self.main_view(w, cx))
            .child(status);
        div()
            .relative()
            .track_focus(&self.focus)
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, w, cx| {
                if v.gesture.is_some() {
                    if e.dragging() {
                        v.move_gesture(e.position, w);
                    } else {
                        v.cancel_gesture();
                    }
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, w, cx| {
                    if v.gesture.is_some() {
                        v.end_gesture(e.position, w);
                        cx.notify()
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if v.gesture.is_some() {
                        v.cancel_gesture();
                        cx.notify()
                    }
                }),
            )
            .on_key_down(cx.listener(|v, k, w, cx| {
                v.key(k);
                v.focus.focus(w, cx);
                cx.notify()
            }))
            .size_full()
            .child(
                div()
                    .id("workspace-viewport")
                    .size_full()
                    .when(
                        viewport.width < px(width) || viewport.height < px(height),
                        |s| s.overflow_scroll(),
                    )
                    .child(content),
            )
            .when(!w.is_maximized() && !w.is_fullscreen(), resize_edges)
    }
}

pub(crate) fn resize_edges(s: Div) -> Div {
    use ResizeEdge::*;
    let edge = |side| {
        div()
            .absolute()
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                cx.stop_propagation();
                w.start_window_resize(side)
            })
    };
    let corner = |side| edge(side).size(px(7.));
    s.child(
        edge(Top)
            .top_0()
            .left_0()
            .w_full()
            .h(px(3.))
            .cursor_ns_resize(),
    )
    .child(
        edge(Bottom)
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(3.))
            .cursor_ns_resize(),
    )
    .child(
        edge(Left)
            .top_0()
            .left_0()
            .h_full()
            .w(px(3.))
            .cursor_ew_resize(),
    )
    .child(
        edge(Right)
            .top_0()
            .right_0()
            .h_full()
            .w(px(3.))
            .cursor_ew_resize(),
    )
    .child(corner(TopLeft).top_0().left_0().cursor_nwse_resize())
    .child(corner(TopRight).top_0().right_0().cursor_nesw_resize())
    .child(corner(BottomLeft).bottom_0().left_0().cursor_nesw_resize())
    .child(
        corner(BottomRight)
            .bottom_0()
            .right_0()
            .cursor_nwse_resize(),
    )
}
