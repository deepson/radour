use super::*;
const COL: f32 = 184.;
const HEADS: [&str; 3] = ["Аудио 1", "MIDI 1", "Мастер"];
pub(super) fn transfer(param: Param, db: i16) -> Div {
    let plot = canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            let dx = f32::from(b.size.width);
            let dy = f32::from(b.size.height);
            let mut r = |x, y, l, h, c| {
                w.paint_quad(fill(
                    Bounds::new(b.origin + point(px(x), px(y)), size(px(l), px(h))),
                    rgb(c),
                ))
            };
            if dy < 3. {
                return;
            }
            for i in 1..4 {
                r(dx * i as f32 / 4., 0., 1., dy, 0x444021);
                r(0., dy * i as f32 / 4., dx, 1., 0x444021)
            }
            let a = daw_lab_audio::amp(db as f32);
            let mix = (db as f32 / 12.).clamp(0., 1.);
            for i in 0..dx as usize {
                let x = i as f32 / dx;
                let y = match param {
                    Param::Gain => a * x,
                    Param::Drive => x + mix * ((a * x).tanh() / a - x),
                };
                r(i as f32, (dy - 2.) * (1. - x), 1., 1., 0x929292);
                r(i as f32, (dy - 2.) * (1. - y).max(0.), 1.1, 1.8, 0x13c5e0);
            }
        },
    )
    .size_full();
    div().bg(rgb(0x040505)).flex_1().min_h_0().child(plot)
}
impl Editor {
    pub(super) fn route_list(&self, cx: &Context<Self>, width: u16) -> Div {
        let mut list = panel()
            .w(px(width.into()))
            .flex_none()
            .bg(rgb(0x171719))
            .p_1()
            .gap_1()
            .child(
                label(crate::tr("Дорожки и шины"), TEXT, 13.)
                    .p_1()
                    .bg(rgb(PANEL)),
            );
        for (i, title) in HEADS.into_iter().enumerate() {
            list = list.child(
                btn(
                    cx,
                    ("select-route", i),
                    title,
                    self.track == i,
                    move |v, _| v.track = i,
                )
                .justify_start()
                .text_size(px(12.)),
            )
        }
        let edit = &self.p.edit;
        let p = &edit.pattern;
        let slot = |i: usize| {
            label(
                format!("↓  {}", edit.labels[i]),
                if edit.bypass { FAINT } else { MINT },
                12.,
            )
            .truncate()
        };
        list.child(div().flex_1())
            .child(label(crate::tr("Сигнал  ·  моно"), FAINT, 12.))
            .child(label(format!("PCM  ·  {}", self.name), TEXT, 13.).truncate())
            .child(slot(0))
            .child(slot(1))
            .when(edit.bypass, |s| {
                s.child(label(crate::tr("Вставки в обход"), AMBER, 12.))
            })
            .child(label(self.route_state(0), TEXT, 12.))
            .child(
                label(
                    crate::i18n::message("MIDI  ·  {} нот", &[format_args!("{}", p.notes.len())]),
                    TEXT,
                    13.,
                )
                .mt_2(),
            )
            .child(label(crate::tr("↓  Синтезатор"), MINT, 12.))
            .child(label(self.route_state(1), TEXT, 12.))
            .child(
                label(
                    crate::i18n::message(
                        "∑  Мастер  {:+} дБ",
                        &[format_args!("{:+}", self.level(2))],
                    ),
                    TEXT,
                    13.,
                )
                .mt_2(),
            )
            .child(label(format!("↓  {}", self.output_name()), MINT, 13.))
            .child(div().h(px(10.)))
    }
    fn heading(&self, cx: &Context<Self>, i: usize) -> Div {
        let p = &self.p.edit.pattern;
        let bg = if i == self.track { 0x793e3f } else { 0x39393a };
        let mut line = row().gap(px(3.)).justify_between().child(
            btn(cx, ("trk", i), HEADS[i], false, move |v, _| v.track = i)
                .border_0()
                .bg(rgb(bg))
                .px_1()
                .text_size(px(13.)),
        );
        if i < 2 {
            line = line.child(
                row()
                    .gap(px(2.))
                    .child(
                        btn(cx, ("m", i), crate::tr("М"), false, move |v, _| {
                            v.track = i;
                            v.change(|e| e.pattern.muted[i] = !e.pattern.muted[i])
                        })
                        .when(p.muted[i], |s| s.bg(rgb(0xe4c617)).text_color(rgb(BASE))),
                    )
                    .child(btn(
                        cx,
                        ("s", i),
                        crate::tr("С"),
                        p.solo[i],
                        move |v, _| {
                            v.track = i;
                            v.change(|e| e.pattern.solo[i] = !e.pattern.solo[i])
                        },
                    )),
            )
        }
        let db = self.level(i);
        let set = move |delta| move |v: &mut Editor, _: &mut Window| v.adjust_fader(i, delta);
        let actions = row()
            .gap(px(3.))
            .child(btn(cx, ("down", i), "−", false, set(-1)))
            .child(
                label(
                    crate::i18n::message("{db:+} дБ", &[format_args!("{db:+}")]),
                    TEXT,
                    12.,
                )
                .p_1()
                .text_center()
                .bg(rgb(0x202021))
                .flex_1(),
            )
            .child(btn(cx, ("up", i), "+", false, set(1)));
        let mut group = panel()
            .w(px(COL))
            .flex_none()
            .bg(rgb(bg))
            .border_l_4()
            .border_color(rgb([0xb7706a, 0x9ca96d, 0x8199af][i]))
            .p_1()
            .gap_1()
            .child(line)
            .child(actions);
        if i == 0 {
            group = group
                .child(div().flex_1())
                .when(self.view.panel != "split", |s| {
                    s.child(label(self.name.clone(), FAINT, 11.).truncate().px_1())
                })
                .child(
                    row().gap(px(2.)).children(
                        [
                            (Param::Gain, crate::tr("Уровень 1")),
                            (Param::Drive, crate::tr("Драйв 2")),
                        ]
                        .into_iter()
                        .map(|(param, title)| {
                            btn(
                                cx,
                                ("automation", param as usize),
                                title,
                                self.param == param,
                                move |v, _| v.act(Action::Focus(param)),
                            )
                            .px_1()
                            .text_size(px(11.))
                            .flex_1()
                        }),
                    ),
                )
        }
        if i == 1 && self.view.panel != "split" {
            group = group.child(
                btn(cx, "to-roll", "Piano Roll   ↗", false, |v, _| {
                    v.track = 1;
                    v.show("piano")
                })
                .text_size(px(12.)),
            )
        }
        group
    }
    fn ruler(&self, cx: &Context<Self>, pixels: f32) -> Div {
        let mut bar = div()
            .flex_1()
            .relative()
            .bg(rgb(0x171719))
            .overflow_hidden()
            .cursor_crosshair();
        let rate = self.p.rate as f64;
        let width = self.frame_width();
        let off = self.origin;
        let ratio = |n: f64| ((n - off) / width) as f32;
        let ticks = (f64::from(pixels) / 60.).clamp(1., 24.);
        let step = [0.1, 0.2, 0.5, 1., 2., 5., 10., 20., 30., 60., 120.]
            .into_iter()
            .find(|step| width / rate / step <= ticks)
            .unwrap_or(180.);
        for i in (off / rate / step).ceil() as u64..=((off + width) / rate / step) as u64 {
            let frame = (i as f64 * step * rate).round();
            let x = ratio(frame);
            if (0.0..0.995).contains(&x) {
                let text = stamp(frame as u64, self.p.rate);
                let text = if step >= 1. {
                    text[..5].to_owned()
                } else {
                    text[..7].to_owned()
                };
                bar = bar.child(
                    label(text, 0xbdbfc2, 11.)
                        .absolute()
                        .left(relative(x))
                        .top(px(1.))
                        .px_1()
                        .border_l_1()
                        .border_color(rgb(BAR)),
                )
            }
        }
        let frames_per_bar = rate * 240. / self.p.edit.pattern.bpm as f64;
        let stride = (width / frames_per_bar / (ticks * 1.8)).ceil().max(1.) as usize;
        for i in ((off / frames_per_bar).ceil() as usize
            ..=((off + width) / frames_per_bar) as usize)
            .step_by(stride)
        {
            let x = ratio(i as f64 * frames_per_bar);
            if (0.0..0.998).contains(&x) {
                bar = bar.child(
                    label(format!("{}", i + 1), FAINT, 11.)
                        .absolute()
                        .left(relative(x))
                        .top(px(19.))
                        .px_1()
                        .border_l_1()
                        .border_color(rgb(0x777777)),
                )
            }
        }
        let mut last = -1.;
        for c in &self.p.cues {
            let x = ratio(c.start as f64);
            if (0.0..1.).contains(&x) && (x - last) * pixels > 86. {
                bar = bar.child(
                    label(
                        c.text
                            .lines()
                            .next()
                            .unwrap_or("")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(12)
                            .collect::<String>(),
                        0x08100a,
                        10.,
                    )
                    .px_1()
                    .absolute()
                    .left(relative(x))
                    .top(px(38.))
                    .bg(rgb(0x5ab96c))
                    .truncate()
                    .max_w(px(84.)),
                );
                last = x;
            }
        }
        let x = ratio(self.pos() as f64);
        if (0.0..=1.).contains(&x) {
            bar = bar.child(
                div()
                    .absolute()
                    .left(relative(x))
                    .w(px(1.))
                    .h_full()
                    .bg(rgb(0xe52e33)),
            )
        }
        let band = panel()
            .w(px(COL))
            .flex_none()
            .px_2()
            .text_right()
            .justify_between()
            .child(label(crate::tr("Минуты:Секунды"), FAINT, 12.))
            .child(label(crate::tr("Такты"), FAINT, 12.))
            .child(label(crate::tr("Маркеры областей"), FAINT, 12.));
        div()
            .flex()
            .flex_row()
            .gap(px(2.))
            .h(px(56.))
            .flex_none()
            .child(band)
            .child(bar.on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.t.seek(v.at(e.position.x));
                    cx.notify()
                }),
            ))
    }
    fn lane(&self, cx: &Context<Self>, midi: bool) -> Div {
        let p = self.p.edit.pattern.clone();
        let rate = f64::from(self.p.rate);
        let len = self.p.frames as f64;
        let width = self.frame_width();
        let off = self.origin;
        let pos = self.pos() as f64;
        let peaks = self.render.peaks.clone();
        let gain = daw_lab_audio::amp(self.p.edit.output_db as f32);
        let draw = canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let dx = f32::from(b.size.width);
                let dy = f32::from(b.size.height);
                let x = |n: f64| ((n - off) / width) as f32 * dx;
                let mut r = |x: f32, y: f32, l: f32, h: f32, c| {
                    let a = x.max(0.);
                    let end = (x + l).min(dx);
                    if end > a {
                        w.paint_quad(fill(
                            Bounds::new(b.origin + point(px(a), px(y)), size(px(end - a), px(h))),
                            rgb(c),
                        ))
                    }
                };
                let beat = rate * 60. / p.bpm as f64;
                for i in (off / beat) as usize..=((off + width) / beat) as usize {
                    r(
                        x(i as f64 * beat),
                        0.,
                        1.,
                        dy,
                        if i % 4 == 0 { 0x707171 } else { 0x4b4d4d },
                    )
                }
                if midi {
                    let line = dy / 18.;
                    for i in 1..18 {
                        r(0., i as f32 * line, dx, 1., 0x3c4041)
                    }
                    for i in (off / (beat * 4.)) as usize..=((off + width) / (beat * 4.)) as usize {
                        for n in &p.notes {
                            let start = x((i as f64 * 4. + n.step as f64 / 4.) * beat);
                            let y = 0.06 + (84. - n.note as f32) / 48. * 0.84;
                            r(
                                start,
                                y * dy,
                                (beat * 0.225 / width) as f32 * dx,
                                line.max(2.) * 0.76,
                                if n.note < 48 { 0xb3a67a } else { 0x91c691 },
                            )
                        }
                    }
                } else {
                    let chunk = (len / 1600.).ceil();
                    for k in 0..dx as usize {
                        let i = ((off + k as f64 / dx as f64 * width) / chunk) as usize;
                        let a = (peaks[i.min(peaks.len() - 1)] * gain).clamp(0., 1.).sqrt()
                            * dy
                            * 0.465;
                        r(k as f32, dy * 0.5 - a, 1., 2. * a, 0xcac1a1)
                    }
                }
                r(x(pos), 0., 1., dy, 0xff3535);
            },
        )
        .size_full();
        div()
            .flex_1()
            .bg(rgb(if midi { 0x353c3b } else { 0x423f3e }))
            .cursor_crosshair()
            .child(draw)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.track = if midi { 1 } else { 2 };
                    v.t.seek(v.at(e.position.x));
                    cx.notify()
                }),
            )
    }
    fn filmstrip(&self, cx: &Context<Self>, video: &crate::video::Video) -> Div {
        let mut strip = div()
            .flex()
            .flex_row()
            .overflow_hidden()
            .flex_1()
            .bg(rgb(0x090909));
        strip = strip.relative();
        for (a, b, thumb) in video.thumbnails() {
            let mut cell = div()
                .absolute()
                .top_0()
                .h_full()
                .left(relative(
                    ((a as f64 - self.origin) / self.frame_width()) as f32,
                ))
                .w(relative(((b - a) as f64 / self.frame_width()) as f32))
                .min_w_0()
                .flex()
                .overflow_hidden()
                .border_l_1()
                .border_color(rgb(0x212121));
            if let Some(frame) = thumb {
                cell = cell.child(img(frame.clone()).size_full().object_fit(ObjectFit::Cover))
            }
            strip = strip.child(cell)
        }
        let ratio = ((self.pos() as f64 - self.origin) / self.frame_width()) as f32;
        if (0.0..1.).contains(&ratio) {
            strip = strip.relative().child(
                div()
                    .absolute()
                    .left(relative(ratio))
                    .w(px(1.))
                    .h_full()
                    .bg(rgb(0xff3030)),
            )
        }
        div()
            .flex()
            .flex_row()
            .gap(px(2.))
            .flex_none()
            .h(px(63.))
            .child(panel().w(px(COL)).flex_none().justify_center().child(btn(
                cx,
                "monitor",
                crate::tr("Видеолинейка   ↗"),
                false,
                |v, _| v.show("video"),
            )))
            .child(strip.cursor_crosshair().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.t.seek(v.at(e.position.x));
                    cx.notify()
                }),
            ))
    }
    pub(super) fn arrangement(&self, cx: &Context<Self>, width: f32) -> Div {
        let row_pair = |i: usize, lane: Div| {
            div()
                .flex()
                .flex_row()
                .gap(px(2.))
                .child(self.heading(cx, i))
                .child(lane)
        };
        let action = self.param as usize;
        let db = self.p.edit.local_db(self.target(), self.param);
        let title = self
            .editing
            .as_ref()
            .map(|t| {
                crate::i18n::message("Новое имя    {t}│    Enter / Esc", &[format_args!("{t}")])
            })
            .unwrap_or_else(|| self.p.edit.labels[action].clone());
        let edit = row()
            .px_1()
            .py_1()
            .gap_1()
            .bg(rgb(PANEL))
            .flex_none()
            .child(label(title, TEXT, 13.).truncate().flex_1())
            .child(button(cx, "dec", "−", false, Action::Level(-1)))
            .child(
                label(
                    crate::i18n::message("{db:+} дБ", &[format_args!("{db:+}")]),
                    TEXT,
                    12.,
                )
                .w(px(45.))
                .text_center(),
            )
            .child(button(cx, "inc", "+", false, Action::Level(1)))
            .child(button(
                cx,
                "boost",
                crate::tr("+3 дБ"),
                false,
                Action::Level(3),
            ))
            .child(button(
                cx,
                "rename-lane",
                crate::tr("Имя  F2"),
                false,
                Action::Rename,
            ))
            .child(button(
                cx,
                "skip",
                crate::tr("Обход"),
                self.p.edit.bypass,
                Action::Bypass,
            ));
        let split = self.view.panel == "split";
        let min_height =
            if split { 325. } else { 413. } + if self.video.is_some() { 65. } else { 0. };
        let content = panel()
            .min_h(px(min_height))
            .h_full()
            .w_full()
            .bg(rgb(0x191919))
            .gap(px(2.))
            .child(self.ruler(cx, (width - COL - 2.).max(1.)))
            .when_some(self.video.as_ref(), |s, video| {
                s.child(self.filmstrip(cx, video))
            })
            .child(
                row_pair(0, self.wave(cx))
                    .flex_1()
                    .min_h(px(if split { 98. } else { 124. })),
            )
            .child(
                row_pair(1, self.lane(cx, true))
                    .h(relative(if split { 0.19 } else { 0.24 }))
                    .min_h(px(if split { 64. } else { 103. })),
            )
            .child(
                row_pair(2, self.lane(cx, false))
                    .h(relative(if split { 0.17 } else { 0.2 }))
                    .min_h(px(if split { 64. } else { 79. })),
            )
            .child(edit);
        div().flex_1().min_w_0().min_h_0().child(
            div()
                .id("tracks")
                .size_full()
                .overflow_y_scroll()
                .child(content),
        )
    }
}
