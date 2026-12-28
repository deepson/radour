// SPDX-License-Identifier: GPL-3.0-or-later
// METER-02. Gain criterion adapted from LoudnessDialog::calculate_gain,
// Copyright (C) 2020 Robin Gareus <robin@gareus.org>.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/loudness_dialog.cc#L725-L781
use super::*;
use daw_control::engine::{ExportReport, Loudness};

const SERIES: [(&str, u32); 3] = [
    ("Средняя", 0x65cf6a),
    ("Кратковременная", 0xd6744f),
    ("Мгновенная", 0x508de1),
];
const LABELS: [&str; 5] = [
    "Пиковые значения",
    "Истинный пик",
    "Средняя громкость",
    "Макс. кратковременная",
    "Макс. мгновенная",
];
const UNITS: [&str; 5] = ["dBFS", "dBTP", "LUFS", "LUFS", "LUFS"];
// Factory values and the conformance test are ported in tenths of a unit
// from Robin Gareus (C) 2021 and (C) 2020, respectively.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/loudness_settings.cc#L37-L55
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/loudness_dialog.cc#L788-L845
type Profile = (&'static str, [i32; 5], [bool; 5], [i32; 2]);
#[rustfmt::skip]
const PROFILES: [Profile; 14] = [
    ("EBU R128",          [   0,  -10, -230,    0,    0], [false,  true,  true, false, false], [ -225,  -235]),
    ("EBU R128 S1",       [   0,  -10, -230, -180,    0], [false,  true,  true,  true, false], [ -225,  -235]),
    ("ATSC A/85",         [   0,  -20, -240,    0,    0], [false,  true,  true,  true, false], [ -220,  -260]),
    ("AES Streaming",     [   0,  -10, -180,    0,    0], [false,  true,  true, false, false], [ -160,  -200]),
    ("ASWG-R001 HOME",    [   0,  -10, -240,    0,    0], [false,  true,  true,  true, false], [ -220,  -260]),
    ("Digital Peak",      [   0,    0,    0,    0,    0], [ true, false, false, false, false], [    0, -2000]),
    ("CD/DVD",            [   0,   -1,  -90,    0,    0], [ true,  true,  true, false, false], [    0, -2000]),
    ("Amazon Music",      [   0,  -20, -140,    0,    0], [false,  true,  true, false, false], [  -90,  -190]),
    ("Apple Music",       [   0,  -10, -160,    0,    0], [false,  true,  true, false, false], [ -150,  -170]),
    ("Deezer",            [   0,  -10, -150,    0,    0], [false,  true,  true, false, false], [ -140,  -160]),
    ("Soundcloud",        [   0,  -10, -100,    0,    0], [false,  true,  true, false, false], [  -80,  -130]),
    ("Spotify",           [   0,  -10, -140,    0,    0], [false,  true,  true, false, false], [  -80,  -200]),
    ("Spotify Loud",      [   0,  -20, -110,    0,    0], [false,  true,  true, false, false], [  -50,  -170]),
    ("Youtube",           [   0,  -10, -140,    0,    0], [false,  true,  true, false, false], [ -130,  -150]),
];

pub(in super::super) fn checks(m: &Loudness) -> [(&'static str, Option<i8>); 10] {
    [0, 3, 6, 7, 8, 9, 10, 11, 12, 13].map(|i| (PROFILES[i].0, conformity(&PROFILES[i], m, 0.)))
}
fn conformity(p: &Profile, m: &Loudness, delta: f32) -> Option<i8> {
    let val = |v: f32| ((v + delta) * 10.).round_ties_even() as i32;
    let [max, min] = p.3;
    for (i, sample) in [m.sample_dbfs, m.true_dbtp].into_iter().enumerate() {
        if p.2[i] && val(sample?) > p.1[i] {
            return Some(1);
        }
    }
    let Some(lu) = m.integrated_lufs.map(val) else {
        return (!p.2[2]).then_some(0);
    };
    Some(if lu > max {
        1
    } else if lu < min {
        -1
    } else {
        0
    })
}

pub(super) struct Settings {
    index: usize,
    enabled: [bool; 5],
    targets: [i32; 5],
    focus: Option<usize>,
    text: String,
    replace: bool,
    visible: [bool; 3],
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            index: 0,
            enabled: PROFILES[0].2,
            targets: PROFILES[0].1,
            focus: None,
            text: String::new(),
            replace: true,
            visible: [true; 3],
        }
    }
}
fn measured(m: &Loudness) -> [Option<f32>; 5] {
    [
        m.sample_dbfs,
        m.true_dbtp,
        m.integrated_lufs,
        m.short_lufs,
        m.momentary_lufs,
    ]
}
fn display(x: f32) -> String {
    format!("{:.1}", if x.abs() < 0.05 { 0. } else { x }).replace('.', ",")
}
fn diff(x: f32) -> String {
    format!("{:+.2}", if x.abs() < 0.005 { 0. } else { x }).replace('.', ",")
}
fn target(text: &str) -> Option<i32> {
    let x = text
        .replace(',', ".")
        .replace('−', "-")
        .parse::<f32>()
        .ok()?;
    (-90.0..=0.).contains(&x).then(|| (x * 10.).round() as i32)
}
impl Settings {
    fn custom(&self) -> bool {
        self.enabled != PROFILES[self.index].2 || self.targets != PROFILES[self.index].1
    }
    fn update(&mut self, i: usize, delta: i32) {
        self.targets[i] = (self.targets[i] + delta).clamp(-900, 0);
        self.enabled[i] = true;
        self.focus = None;
    }
    fn pick(&mut self, i: usize) {
        self.focus = Some(i);
        self.text = display(self.targets[i] as f32 / 10.);
        self.replace = true;
    }
    fn finish(&mut self) -> bool {
        if let Some(i) = self.focus {
            let Some(x) = target(&self.text) else {
                return false;
            };
            self.targets[i] = x;
            self.enabled[i] = true;
            self.focus = None;
        }
        true
    }
    fn missing(&self, m: &Loudness) -> Option<usize> {
        measured(m)
            .iter()
            .enumerate()
            .position(|(i, x)| self.enabled[i] && x.is_none())
    }
    fn change(&self, m: &Loudness) -> Option<f32> {
        // A short excerpt may have a true peak but no integrated level.
        // Never silently fall back to peak-only normalization in this case.
        if self.missing(m).is_some() {
            return None;
        }
        measured(m)
            .into_iter()
            .enumerate()
            .filter_map(|(i, x)| self.enabled[i].then_some(self.targets[i] as f32 / 10. - x?))
            .reduce(f32::min)
    }
}

fn adjusted(l: &Settings, r: &ExportReport, revision: u64) -> Option<f32> {
    if r.measured_revision != Some(revision) || l.focus.is_some() {
        return None;
    }
    let m = r.measurement.as_ref()?;
    let out = m.output_db + l.change(m)?;
    (-40.0..=40.).contains(&out).then_some(out)
}

fn chart(m: Option<&Loudness>, l: &Settings) -> Div {
    let samples = m.map(|x| x.graph.clone());
    let visible = l.visible;
    let guide = l.enabled[2].then_some(l.targets[2] as f32 / 10.);
    let floor = m
        .into_iter()
        .flat_map(measured)
        .flatten()
        .chain(guide)
        .filter(|x| *x > -100.)
        .fold(-40f32, f32::min);
    let floor = (floor / 10.).floor().clamp(-10., -4.) * 10. - 5.;
    let ceiling = if m.and_then(|m| m.momentary_lufs).is_some_and(|x| x > -7.) {
        5.
    } else {
        -7.
    };
    let y = move |v: f32| ((ceiling - v) / (ceiling - floor)).clamp(0., 1.);
    let mut body = div()
        .flex_1()
        .min_h_0()
        .bg(rgb(0x080808))
        .relative()
        .overflow_hidden();
    for db in (-100..=0)
        .step_by(10)
        .filter(|&v| v as f32 >= floor && v as f32 <= ceiling)
    {
        body = body.child(
            label(db.to_string(), MUTED)
                .absolute()
                .top(relative(y(db as f32)))
                .mt(px(-6.))
                .w(px(25.))
                .text_right()
                .text_size(px(10.)),
        );
    }
    let empty = m.is_some_and(|m| m.integrated_lufs.is_none() && m.momentary_lufs.is_none());
    body.child(
        div()
            .absolute()
            .left(px(31.))
            .right(px(8.))
            .top_0()
            .bottom_0()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let width = f32::from(b.size.width);
                        let height = f32::from(b.size.height);
                        let point_at = |x: f32, value: f32| {
                            b.origin + point(px(x * width), px(y(value) * height))
                        };
                        let hline = |w: &mut Window, v, c| {
                            w.paint_quad(fill(
                                Bounds::new(point_at(0., v), size(px(width), px(0.5))),
                                rgb(c),
                            ));
                        };
                        for v in (-100..=0)
                            .step_by(10)
                            .filter(|&v| v as f32 >= floor && v as f32 <= ceiling)
                        {
                            hline(w, v as f32, 0x423e3e);
                        }
                        for i in 0..=8 {
                            w.paint_quad(fill(
                                Bounds::new(
                                    point_at(i as f32 / 8., ceiling),
                                    size(px(0.5), px(height)),
                                ),
                                rgb(0x363434),
                            ));
                        }
                        if let Some(v) = guide {
                            hline(w, v, 0x38683d);
                        }
                        let Some(series) = &samples else { return };
                        for n in (0..3).filter(|&n| visible[n]).rev() {
                            let mut path =
                                PathBuilder::stroke(px(if n == 0 { 1.25 } else { 0.85 }));
                            let mut any = false;
                            let mut last = None;
                            for (i, p) in series.iter().enumerate() {
                                if let Some(v) = p[n] {
                                    let x = i as f32 / series.len() as f32;
                                    let pos = point_at(x, v);
                                    if let Some(prev) = last {
                                        path.line_to(point_at(x, prev));
                                        path.line_to(pos);
                                        any = true;
                                    } else {
                                        path.move_to(pos);
                                    }
                                }
                                last = p[n];
                            }
                            if let Some(v) = last {
                                path.line_to(point_at(1., v));
                            }
                            if any && let Ok(p) = path.build() {
                                w.paint_path(p, rgb(SERIES[n].1));
                            }
                        }
                    },
                )
                .size_full(),
            ),
    )
    .when(empty, |b| {
        b.child(
            label(crate::tr("Недостаточно сигнала для измерения LUFS"), MUTED)
                .absolute()
                .top(relative(0.45))
                .w_full()
                .text_center(),
        )
    })
}

impl Dialog {
    fn reading<'a>(&self, s: &'a State) -> Option<&'a ExportReport> {
        let span = &self.spans[self.span];
        s.snap.session.transport.export().filter(|j| {
            self.submitted
                && j.format == "analysis"
                && j.start == span.start
                && j.total == span.end - span.start
        })
    }
    pub(super) fn loudness_status(&self, s: Option<&State>, l: &Settings) -> Value {
        let report = s.and_then(|s| self.reading(s));
        json!({"plan":self.plan(),"submitted":self.submitted,"profile":PROFILES[l.index].0,"targets":l.targets.map(|x| x as f32/10.),
            "enabled":l.enabled,"series":l.visible,"edit":l.focus,"proposal_db":s.and_then(|s|s.music.output_post.then_some(adjusted(l,report?,s.snap.version.revision)?)),
            "custom":l.custom(),"conformity":PROFILES.map(|p|report.and_then(|r|{let m=r.measurement.as_ref()?;conformity(&p,m,l.change(m)?) }))})
    }
    pub(super) fn render_loudness(
        &self,
        v: &Live,
        cx: &Context<Live>,
        s: &State,
        l: &Settings,
    ) -> Div {
        let span = &self.spans[self.span];
        let rate = s.model.rate;
        let transport = &s.snap.session.transport;
        let running = transport.exporting();
        let job = self.reading(s).filter(|_| !v.waiting);
        let m = job.and_then(|j| j.measurement.as_ref());
        let delta = m.and_then(|m| l.change(m));
        let out = m.and_then(|m| Some(m.output_db + delta?));
        let valid = s.music.output_post
            && job
                .and_then(|j| adjusted(l, j, s.snap.version.revision))
                .is_some();
        let (w, h) = v.dimensions;
        let width = (w - 14.).clamp(600., 882.);
        let height = (h - 14.).clamp(388., 543.);
        let current = job.is_none_or(|j| {
            j.measured_revision
                .is_none_or(|r| r == s.snap.version.revision)
        });
        let missing = m.and_then(|m| l.missing(m));
        let message = if running {
            let percent = job.map_or(0, |j| 100 * j.done / j.total.max(1));
            crate::i18n::message("Анализ…  {percent}%", &[format_args!("{percent}")])
        } else if !current {
            crate::tr("Микс изменён. Повторите анализ").to_owned()
        } else if let Some(j) = job
            && j.state == "failed"
        {
            crate::i18n::message(
                "Ошибка анализа · {}",
                &[format_args!("{}", j.reason.as_deref().unwrap_or("Vamp"))],
            )
        } else if !s.music.output_post {
            crate::tr("Регулятор стоит перед выходом").into()
        } else if l.focus.is_some() {
            crate::tr("Введите от −90 до 0, затем Enter").into()
        } else if let Some(i) = missing {
            crate::i18n::message(
                "Нет данных · {}. Выберите более длинный отрезок",
                &[format_args!("{}", crate::tr(LABELS[i]))],
            )
        } else if out.is_some_and(|v| v.abs() > 40.) {
            crate::tr("Итог выходит за ±40 дБ").into()
        } else if let Some(lra) = m.and_then(|x| x.range_lu) {
            crate::i18n::message(
                "Диапазон громкости  {} LU",
                &[format_args!("{}", display(lra))],
            )
        } else {
            crate::tr("Стерео  ·  выход мастера").into()
        };
        let mut head = pack()
            .w_full()
            .h(px(23.))
            .child(v.dialog_caption(cx, crate::tr("Анализ и нормализация громкости")))
            .child(tool(cx, "loud-left", "‹", false, |v, _, _| v.next_span(true)).w(px(23.)))
            .child(
                label(span.name.clone(), INK)
                    .w(px(167.))
                    .truncate()
                    .text_center(),
            )
            .child(tool(cx, "loud-right", "›", false, |v, _, _| v.next_span(false)).w(px(23.)));
        head = head.child(
            tool(
                cx,
                "loud-run",
                if m.is_some() {
                    crate::tr("Повторить анализ")
                } else {
                    crate::tr("Проанализировать")
                },
                false,
                |v, _, _| v.submit_export(),
            )
            .w(px(134.))
            .when(running, |b| b.opacity(0.45)),
        );
        let mut keys = pack()
            .w_full()
            .h(px(20.))
            .child(label(clock(span.start as u64, rate), MUTED).w(px(84.)))
            .child(div().flex_1());
        for (i, (name, color)) in SERIES.iter().copied().enumerate() {
            keys = keys.child(
                tool(
                    cx,
                    ("loud-show", i),
                    crate::tr(name),
                    false,
                    move |v, _, _| v.configure_loudness(|l| l.visible[i] = !l.visible[i]),
                )
                .text_size(px(11.))
                .text_color(rgb(if l.visible[i] { color } else { MUTED })),
            );
        }
        keys = keys
            .child(div().flex_1())
            .child(label(clock(span.end as u64, rate), MUTED));
        let mut rows = stack().w(px(492.)).gap(px(2.)).flex_none().child(
            pack()
                .h(px(16.))
                .child(label(crate::tr("Ограничения"), MUTED).w(px(190.)))
                .child(label(crate::tr("Цель"), MUTED).w(px(100.)).text_center())
                .child(label(crate::tr("Измерено"), MUTED).w(px(95.)).text_right())
                .child(label(crate::tr("Разница"), MUTED).w(px(87.)).text_right()),
        );
        for i in 0..5 {
            let x = m.and_then(|m| measured(m)[i]);
            let level = l.targets[i] as f32 / 10.;
            let color = if missing == Some(i) {
                GOLD
            } else if l.enabled[i] {
                INK
            } else {
                MUTED
            };
            let typed = l.focus == Some(i);
            let input = label(
                if typed {
                    format!("{}{}", l.text, if l.replace { "" } else { "│" })
                } else {
                    display(level)
                },
                if typed && target(&l.text).is_none() {
                    0xf07878
                } else {
                    color
                },
            )
            .w(px(56.))
            .h(px(19.))
            .text_center()
            .bg(if typed {
                dialog_style::selected(0x2a5873)
            } else {
                dialog_style::entry(BLACK)
            })
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.configure_loudness(|l| l.pick(i));
                    cx.notify()
                }),
            );
            let step = |id: &'static str, sign, txt: &'static str| {
                tool(cx, (id, i), txt, false, move |v, w, _| {
                    let by = if w.modifiers().shift { 10 } else { 1 };
                    v.configure_loudness(|l| l.update(i, sign * by));
                })
                .w(px(21.))
                .px_0()
            };
            rows = rows.child(
                pack()
                    .h(px(21.))
                    .child(
                        tool(
                            cx,
                            ("loud-on", i),
                            crate::tr(LABELS[i]),
                            false,
                            move |v, _, _| v.configure_loudness(|l| l.enabled[i] = !l.enabled[i]),
                        )
                        .justify_start()
                        .text_size(px(11.))
                        .w(px(190.))
                        .text_color(rgb(color))
                        .child(div().flex_1())
                        .child(mixer::lamp(l.enabled[i])),
                    )
                    .child(step("loud-minus", -1, "−"))
                    .child(input)
                    .child(step("loud-plus", 1, "+"))
                    .child(
                        label(
                            x.map_or_else(
                                || "—".into(),
                                |x| format!("{} {}", display(x), UNITS[i]),
                            ),
                            INK,
                        )
                        .w(px(95.))
                        .text_right(),
                    )
                    .child(
                        label(
                            x.map_or_else(
                                || "—".into(),
                                |x| {
                                    format!(
                                        "{} {}",
                                        diff(level - x),
                                        if i < 2 { crate::tr("дБ") } else { "LU" }
                                    )
                                },
                            ),
                            color,
                        )
                        .w(px(87.))
                        .text_right(),
                    ),
            );
        }
        let mut totals = stack().flex_1().gap(px(2.));
        if width >= 802. {
            totals = totals.child(
                label(
                    crate::tr("После коррекции      ✓ в норме     ↓ тихо     ↑ громко"),
                    MUTED,
                )
                .text_size(px(10.))
                .h(px(16.)),
            );
            for row in 0..5 {
                let mut line = pack().w_full();
                for col in 0..3 {
                    let i = col * 5 + row;
                    let Some(p) = PROFILES.get(i) else {
                        line = line.child(div().flex_1());
                        break;
                    };
                    let (sym, color) = match m.and_then(|m| conformity(p, m, delta?)) {
                        Some(0) => ("✓", 0x71e17d),
                        Some(-1) => ("↓", GOLD),
                        Some(_) => ("↑", 0xff9494),
                        None => ("·", MUTED),
                    };
                    line = line.child(
                        pack()
                            .flex_1()
                            .min_w_0()
                            .child(
                                tool(
                                    cx,
                                    ("loud-profile", i),
                                    p.0,
                                    !l.custom() && i == l.index,
                                    move |v, _, _| v.loud_profile(i),
                                )
                                .text_size(px(10.))
                                .flex_1()
                                .min_w_0()
                                .px_0()
                                .truncate(),
                            )
                            .child(label(sym, color).w(px(10.)).text_center()),
                    );
                }
                totals = totals.child(line);
            }
        } else {
            let prev = (l.index + PROFILES.len() - 1) % PROFILES.len();
            let next = (l.index + 1) % PROFILES.len();
            totals = totals
                .child(label(crate::tr("Профиль"), MUTED))
                .child(tool(cx, "loud-prev", "‹", false, move |v, _, _| {
                    v.loud_profile(prev)
                }))
                .child(
                    label(PROFILES[l.index].0, INK)
                        .text_size(px(10.))
                        .truncate(),
                )
                .child(tool(cx, "loud-next", "›", false, move |v, _, _| {
                    v.loud_profile(next)
                }));
        }
        let mut summary = pack().h(px(23.)).w_full();
        for (title, value) in [
            (crate::tr("Выход мастера"), s.music.output_db),
            (crate::tr("Поправка"), delta),
            (crate::tr("Итог"), out),
        ] {
            summary = summary.child(label(title, MUTED).pl_1()).child(
                label(
                    value.map_or_else(
                        || "—".to_owned(),
                        |x| crate::i18n::message("{} дБ", &[format_args!("{}", diff(x))]),
                    ),
                    INK,
                )
                .w(px(70.))
                .text_right(),
            );
        }
        summary = summary.child(div().flex_1()).child(
            label(
                message,
                if current && missing.is_none() {
                    MUTED
                } else {
                    GOLD
                },
            )
            .min_w_0()
            .truncate(),
        );
        let footer = pack()
            .h(px(23.))
            .child(
                label(
                    if m.is_none() {
                        crate::tr("Анализ сохраняет рабочую копию. Аудиофайл не создаётся.")
                            .to_owned()
                    } else {
                        crate::i18n::message(
                            "{} · Меняется выход мастера. Фейдер и автоматизация сохраняются.",
                            &[format_args!(
                                "{}",
                                if l.custom() {
                                    crate::tr("Свой профиль")
                                } else {
                                    PROFILES[l.index].0
                                }
                            )],
                        )
                    },
                    MUTED,
                )
                .flex_1()
                .truncate(),
            )
            .child(
                tool(
                    cx,
                    "loud-apply",
                    crate::tr("Применить"),
                    false,
                    |v, _, _| v.apply_loudness(),
                )
                .w(px(105.))
                .when(valid, |b| b.border_color(dialog_style::mint(0x70b56a)))
                .when(!valid, |b| b.opacity(0.45)),
            )
            .child(
                tool(
                    cx,
                    "loud-close",
                    if running {
                        crate::tr("Остановить")
                    } else {
                        crate::tr("Закрыть")
                    },
                    false,
                    |v, _, _| v.dismiss_export(),
                )
                .w(px(99.)),
            );
        let offset = v.dialog_offset(width, height, false);
        let panel = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .w(px(width))
            .h(px(height))
            .p(px(9.))
            .gap(px(6.))
            .text_size(px(11.))
            .text_color(rgb(surface(INK)))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .child(head)
            .child(chart(m, l))
            .child(keys)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(133.))
                    .child(rows)
                    .child(totals),
            )
            .child(summary)
            .child(footer);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .bg(dialog_style::scrim(0))
            .child(panel)
    }
}
impl Live {
    pub(in super::super) fn can_measure(&self) -> bool {
        !self.arming
            && self.gesture.is_none()
            && !self.offline
            && self.state.as_ref().is_some_and(|s| {
                let t = &s.snap.session.transport;
                t.stopped
                    && !t.adjusting
                    && !t.rolling
                    && !t.exporting()
                    && s.punch.is_none()
                    && s.music.console.iter().any(|r| r.master && r.outputs == 2)
            })
    }

    pub(in super::super) fn master_output(
        &self,
        cx: &Context<Self>,
        s: &State,
        narrow: bool,
    ) -> Div {
        let db = s.music.output_db.unwrap_or(0.);
        let enabled = self.can_measure();
        let launch = |v: &mut Live, _: &mut Window, _: &mut Context<Live>| {
            if v.can_measure() {
                v.open_export(4);
            } else {
                v.status = crate::tr("Для анализа остановите воспроизведение").into();
            }
        };
        pack()
            .w_full()
            .h(px(21.))
            .child(
                tool(cx, "loud-open", "LAN", false, launch)
                    .px(px(3.))
                    .text_size(px(if narrow { 9. } else { 11. }))
                    .when(!enabled, |b| b.opacity(0.5)),
            )
            .child(
                label(
                    if narrow {
                        format!("{db:+.1}")
                    } else {
                        crate::i18n::message("{} дБ", &[format_args!("{}", diff(db))])
                    },
                    INK,
                )
                .text_size(px(if narrow { 9. } else { 11. }))
                .text_center()
                .flex_1()
                .h(px(19.))
                .line_height(px(19.))
                .bg(if db.abs() < 0.005 {
                    dialog_style::panel(0x273b4f)
                } else {
                    dialog_style::selected(0x345976)
                })
                .cursor_pointer()
                .hover(|b| b.bg(dialog_style::hover(0x436681)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        if e.modifiers.control && v.can_measure() {
                            v.send(Action::Console(
                                json!({"op":"console.master_volume","db":0.}),
                            ));
                        } else {
                            launch(v, w, cx);
                        }
                        cx.notify()
                    }),
                ),
            )
    }

    fn next_span(&mut self, back: bool) {
        if self.waiting
            || self
                .state
                .as_ref()
                .is_some_and(|s| s.snap.session.transport.exporting())
        {
            return;
        }
        if let Some(d) = self.export_dialog.as_mut() {
            let count = d.spans.len();
            d.span = (d.span + if back { count - 1 } else { 1 }) % count;
            d.submitted = false;
        }
    }
    fn configure_loudness(&mut self, edit: impl FnOnce(&mut Settings)) {
        if let Some(l) = self
            .export_dialog
            .as_mut()
            .and_then(|d| d.loudness.as_mut())
        {
            if !l.finish() {
                return;
            }
            edit(l);
        }
    }
    fn loud_profile(&mut self, i: usize) {
        self.configure_loudness(|l| {
            l.index = i;
            l.targets = PROFILES[i].1;
            l.enabled = PROFILES[i].2;
        });
    }
    fn apply_loudness(&mut self) {
        if self.waiting || !self.can_measure() {
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let Some(d) = &self.export_dialog else { return };
        let Some(report) = d.reading(s) else { return };
        let Some(l) = &d.loudness else { return };
        let revision = s.snap.version.revision;
        if s.music.output_post
            && let Some(db) = adjusted(l, report, revision)
        {
            self.export_dialog = None;
            self.send(Action::Release(
                revision,
                json!({"op":"console.master_volume","db":db}),
            ));
        }
    }
    pub(super) fn loudness_key(&mut self, k: &Keystroke) {
        let Some(l) = self
            .export_dialog
            .as_mut()
            .and_then(|d| d.loudness.as_mut())
        else {
            return;
        };
        if let Some(i) = l.focus {
            match k.key.as_str() {
                "enter" | "return" => {
                    l.finish();
                }
                "escape" => l.focus = None,
                "tab" if l.finish() => l.pick((i + if k.modifiers.shift { 4 } else { 1 }) % 5),
                "backspace" | "delete" => {
                    if l.replace {
                        l.text.clear()
                    } else {
                        l.text.pop();
                    }
                    l.replace = false;
                }
                "up" | "down" => l.update(i, if k.key == "up" { 1 } else { -1 }),
                "a" | "ф" if k.modifiers.control || k.modifiers.platform => l.replace = true,
                key => {
                    let code = match key {
                        "minus" | "-" => "-",
                        "period" | "comma" | "." | "," => ",",
                        _ => key,
                    };
                    if code.len() == 1
                        && (code.as_bytes()[0].is_ascii_digit() || matches!(code, "-" | ","))
                    {
                        if l.replace {
                            l.text.clear();
                            l.replace = false;
                        }
                        if l.text.len() < 7 {
                            l.text.push_str(code);
                        }
                    }
                }
            }
            return;
        }
        match k.key.as_str() {
            "escape" => self.dismiss_export(),
            "enter" | "return" if k.modifiers.control || k.modifiers.platform => {
                self.apply_loudness()
            }
            "enter" | "return" => self.submit_export(),
            "left" | "right" => self.next_span(k.key == "left"),
            "tab" => l.pick(2),
            "1" | "2" | "3" | "4" => self.loud_profile(usize::from(k.key.as_bytes()[0] - b'1')),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Loudness, PROFILES, Settings, conformity, target};
    #[test]
    fn require_all_selected_measurements_and_take_most_restrictive_ceiling() {
        let mut m = Loudness {
            output_db: 0.,
            sample_dbfs: None,
            true_dbtp: None,
            integrated_lufs: None,
            short_lufs: None,
            momentary_lufs: None,
            range_lu: None,
            graph: Default::default(),
        };
        let mut l = Settings::default();
        assert_eq!(l.change(&m), None);
        m.integrated_lufs = Some(-29.);
        assert_eq!(l.change(&m), None);
        l.enabled[1] = false;
        assert_eq!(l.change(&m), Some(6.));
        l.enabled[1] = true;
        m.true_dbtp = Some(-1.5);
        assert_eq!(l.change(&m), Some(0.5));
        assert_eq!(conformity(&PROFILES[0], &m, 0.5), Some(-1));
        m.integrated_lufs = Some(-24.);
        assert_eq!(conformity(&PROFILES[0], &m, 0.5), Some(0));
        assert_eq!(conformity(&PROFILES[0], &m, 0.56), Some(1));
        assert_eq!(conformity(&PROFILES[0], &m, 0.44), Some(-1));
        assert_eq!(conformity(&PROFILES[0], &m, 0.46), Some(0));
        assert_eq!(conformity(&PROFILES[2], &m, 0.), Some(1));
        m.integrated_lufs = None;
        assert_eq!(conformity(&PROFILES[0], &m, 0.), None);
        m.sample_dbfs = Some(-0.2);
        assert_eq!(conformity(&PROFILES[5], &m, 0.), Some(0));
        l.enabled[2] = false;
        m.true_dbtp = Some(0.25);
        assert_eq!(l.change(&m), Some(-1.25));
        assert_eq!(target("−21,7"), Some(-217));
        for n in ["-inf", "NaN", "-91", "1"] {
            assert_eq!(target(n), None);
        }
    }
}
