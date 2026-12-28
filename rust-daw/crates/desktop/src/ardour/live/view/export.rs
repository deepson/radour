// SPDX-License-Identifier: GPL-3.0-or-later
// Native export dialog and compact Quick Export, scoped to the working copy.
use super::*;
mod loudness;
pub(super) use loudness::checks;

const FORMATS: [&str; 6] = ["wav", "bwf", "flac", "aiff", "caf", "w64"];
const PROFILES: [(&str, u8); 6] = [
    ("wav", 24),
    ("wav", 32),
    ("bwf", 24),
    ("flac", 24),
    ("wav", 16),
    ("aiff", 24),
];
#[derive(Clone)]
struct Span {
    name: String,
    start: i64,
    end: i64,
}
pub(super) struct Dialog {
    loudness: Option<loudness::Settings>,
    compact: bool,
    tab: usize,
    spans: Vec<Span>,
    span: usize,
    routes: Vec<String>,
    stems: bool,
    format: &'static str,
    smf_type: Option<u16>,
    ppqn: u16,
    bits: u8,
    dither: bool,
    normalize: bool,
    peak: i32,
    label: String,
    typing: bool,
    replace: bool,
    submitted: bool,
}
fn can_export(r: &Strip, midi: bool) -> bool {
    !r.master
        && if midi {
            r.midi_outputs == 1
        } else {
            (1..=32).contains(&r.outputs)
        }
}
fn format_name(format: &str, bits: u8) -> String {
    if format == "midi" {
        return "MIDI · SMF".into();
    }
    format!(
        "{}   ·   {}",
        format.to_uppercase(),
        if bits == 32 {
            "32 float".into()
        } else {
            crate::i18n::message("{bits} бит", &[format_args!("{bits}")])
        }
    )
}
impl Dialog {
    fn plan(&self) -> Value {
        let span = &self.spans[self.span];
        if self.loudness.is_some() {
            return json!({"start":span.start,"end":span.end,"format":"analysis"});
        }
        if self.format == "midi" {
            let mut plan = json!({"start":span.start,"end":span.end,"format":"midi","label":self.label.trim(),"routes":self.routes});
            if let Some(kind) = self.smf_type {
                plan["smf_type"] = json!(kind);
                plan["ppqn"] = json!(self.ppqn);
            }
            return plan;
        }
        json!({"start":span.start,"end":span.end,"format":self.format,"bits":self.bits,"label":self.label.trim(),
            "routes":self.routes,"dither":self.dither,"normalize":self.normalize,"peak":self.peak as f64/10.})
    }
    pub(super) fn status(&self, state: Option<&State>) -> Value {
        if let Some(levels) = &self.loudness {
            return self.loudness_status(state, levels);
        }
        json!({"quick":self.compact,"stems":self.stems,"valid":!self.invalid(),"tab":self.tab,"plan":self.plan(),"submitted":self.submitted})
    }
    fn invalid(&self) -> bool {
        self.bad_name() || (self.stems && self.routes.is_empty())
    }
    fn bad_name(&self) -> bool {
        let name = self.label.trim();
        name.is_empty()
            || name.len() > 96
            || name.starts_with('.')
            || name.ends_with('.')
            || name
                .chars()
                .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
    }
    fn change_format(&mut self, fmt: &'static str, bits: u8) {
        self.format = fmt;
        self.bits = if fmt == "flac" { bits.min(24) } else { bits };
        self.dither = self.bits == 16;
    }
    fn step(&mut self, format: bool, back: bool) {
        if format {
            let at = PROFILES
                .iter()
                .position(|p| *p == (self.format, self.bits))
                .unwrap_or(0);
            let count = PROFILES.len();
            let (f, b) = PROFILES[(at + if back { count - 1 } else { 1 }) % count];
            self.change_format(f, b);
        } else {
            let count = self.spans.len();
            self.span = (self.span + if back { count - 1 } else { 1 }) % count;
        }
    }
    fn selection(&mut self, id: &str) {
        self.stems = true;
        if let Some(i) = self.routes.iter().position(|route| route == id) {
            self.routes.remove(i);
        } else if self.routes.len() < 32 {
            self.routes.push(id.into());
        }
    }
    fn input(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if ctrl && matches!(key, "a" | "ф") {
            self.replace = true;
            return;
        }
        if matches!(key, "delete" | "backspace") {
            if self.replace {
                self.label.clear()
            } else {
                self.label.pop();
            }
            self.replace = false;
            return;
        }
        let text = if ctrl && matches!(key, "v" | "м") {
            cx.read_from_clipboard().and_then(|i| i.text())
        } else if ctrl || k.modifiers.alt {
            None
        } else if key == "space" {
            Some(" ".into())
        } else {
            k.key_char
                .clone()
                .or_else(|| (key.chars().count() == 1).then(|| key.into()))
        };
        if let Some(text) = text {
            for c in text.chars().filter(|c| !c.is_control()) {
                if self.replace {
                    self.label.clear();
                    self.replace = false;
                }
                if self.label.len() >= 100 {
                    break;
                }
                self.label.push(c)
            }
        }
    }
    fn choice(
        cx: &Context<Live>,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        on: bool,
        f: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        tool(cx, id, title, on, move |v, _, _| {
            if let Some(d) = v.export_dialog.as_mut() {
                d.typing = false;
                f(d)
            }
        })
        .text_size(px(11.))
        .h(px(22.))
    }
    fn caption(title: &'static str) -> Div {
        label(title, MUTED)
            .w(px(90.))
            .flex_none()
            .text_right()
            .pr(px(6.))
    }
    fn quick(&self, cx: &Context<Live>) -> Div {
        let mut body = stack().gap(px(2.));
        for (i, title, value) in [
            (
                0usize,
                crate::tr("Формат"),
                format_name(self.format, self.bits),
            ),
            (1, crate::tr("Отрезок"), self.spans[self.span].name.clone()),
        ] {
            body = body.child(
                pack()
                    .child(Self::caption(title))
                    .child(
                        Self::choice(cx, ("quick-prev", i), "‹", false, move |d| {
                            d.step(i == 0, true)
                        })
                        .w(px(20.)),
                    )
                    .child(
                        Self::choice(cx, ("quick-value", i), value, false, move |d| {
                            d.step(i == 0, false)
                        })
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                    )
                    .child(
                        Self::choice(cx, ("quick-next", i), "›", false, move |d| {
                            d.step(i == 0, false)
                        })
                        .w(px(20.)),
                    ),
            );
        }
        body.child(
            pack()
                .child(Self::caption(crate::tr("Папка")))
                .child(
                    label(format!("export/{}", self.label), INK)
                        .truncate()
                        .flex_1(),
                )
                .child(Self::choice(
                    cx,
                    "export-expand",
                    crate::tr("Подробнее…"),
                    false,
                    |d| d.compact = false,
                )),
        )
    }
    fn settings(&self, cx: &Context<Live>, s: &State) -> Div {
        let mut formats = pack().child(Self::caption(crate::tr("Формат")));
        for (i, fmt) in FORMATS.iter().copied().enumerate() {
            formats = formats.child(
                Self::choice(
                    cx,
                    ("format", i),
                    fmt.to_uppercase(),
                    self.format == fmt,
                    move |d| d.change_format(fmt, d.bits),
                )
                .w(px(61.)),
            );
        }
        let mut bits = pack().child(Self::caption(crate::tr("Разрядность")));
        for n in [16, 24, 32] {
            if n == 32 && self.format == "flac" {
                continue;
            }
            bits = bits.child(
                Self::choice(
                    cx,
                    ("bits", n as usize),
                    if n == 32 {
                        "32 float".into()
                    } else {
                        n.to_string()
                    },
                    self.bits == n,
                    move |d| d.change_format(d.format, n),
                )
                .w(px(61.)),
            );
        }
        bits = bits.child(label(
            crate::i18n::message(
                "    {} Гц    ·    частота сессии",
                &[format_args!("{}", s.snap.session.rate)],
            ),
            MUTED,
        ));
        let mut gain = pack()
            .child(Self::caption(crate::tr("Обработка")))
            .child(Self::choice(
                cx,
                "normal",
                crate::tr("Нормировать по пику"),
                self.normalize,
                |d| d.normalize = !d.normalize,
            ))
            .child(Self::choice(cx, "peak-less", "−", false, |d| {
                d.normalize = true;
                d.peak = (d.peak - 1).max(-600)
            }))
            .child(
                label(
                    crate::i18n::message(
                        "{:.1} дБFS",
                        &[format_args!("{:.1}", self.peak as f64 / 10.)],
                    ),
                    if self.normalize { INK } else { MUTED },
                )
                .text_center()
                .w(px(68.)),
            )
            .child(Self::choice(cx, "peak-more", "+", false, |d| {
                d.normalize = true;
                d.peak = (d.peak + 1).min(0)
            }));
        if self.bits != 32 {
            gain = gain.child(Self::choice(
                cx,
                "dither",
                crate::tr("Дизеринг TPDF"),
                self.dither,
                |d| d.dither = !d.dither,
            ));
        }
        let name = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h(px(22.))
            .items_center()
            .overflow_hidden()
            .px(px(4.))
            .bg(dialog_style::entry(BLACK))
            .border_1()
            .border_color(if self.typing {
                dialog_style::accent(0x69b7d5)
            } else {
                dialog_style::edge(0x232323)
            })
            .cursor_text()
            .child(
                label(
                    format!(
                        "{}{}",
                        self.label,
                        if self.typing && !self.replace {
                            "│"
                        } else {
                            ""
                        }
                    ),
                    INK,
                )
                .bg(if self.typing && self.replace {
                    dialog_style::selected(0x336b85)
                } else {
                    dialog_style::entry(BLACK)
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if let Some(d) = v.export_dialog.as_mut() {
                        d.typing = true;
                        d.replace = true
                    }
                    cx.notify();
                }),
            );
        let folder = s.model.file.parent().unwrap().join("export");
        stack()
            .gap(px(6.))
            .pt(px(6.))
            .map(|b|if self.format=="midi"{
                let mut types=pack().gap(px(4.)).child(Self::caption(crate::tr("Файл")));
                for (i,(kind,title)) in [(None,crate::tr("По выходам")),(Some(0),"SMF 0"),(Some(1),"SMF 1")].into_iter().enumerate() {
                    types=types.child(Self::choice(cx,("smf-kind",i),title,self.smf_type==kind,move|d|d.smf_type=kind));
                }
                let description=match self.smf_type {
                    Some(0)=>crate::tr("Один трек с темпом и размером сессии. Одинаковые MIDI-каналы объединяются."),
                    Some(_)=>crate::tr("Темп и размер сессии в первом треке. Далее по треку на каждый выбранный MIDI-выход."),
                    None=>crate::tr("По отдельному файлу на каждый MIDI-выход, без карты темпа. Звук инструмента экспортируется отдельно."),
                };
                if self.smf_type.is_some() {
                    types=types.child(label("PPQN",MUTED).pl_2());
                    for (i,ticks) in [96,480,960,1920].into_iter().enumerate() {
                        types=types.child(Self::choice(cx,("smf-ppqn",i),ticks.to_string(),self.ppqn==ticks,move|d|d.ppqn=ticks));
                    }
                }
                b.child(types).child(label(description,MUTED))
            }else{
                b.child(formats).child(bits).child(gain)
            })
            .child(
                label(crate::tr("Расположение"), INK)
                    .mt(px(6.))
                    .font_weight(FontWeight::BOLD),
            )
            .child(
                pack()
                    .child(Self::caption(crate::tr("Папка")))
                    .child(
                        label(folder.display().to_string(), MUTED)
                            .truncate()
                            .flex_1(),
                    )
                    .child(
                        tool(
                            cx,
                            "export-path",
                            crate::tr("Копировать путь"),
                            false,
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    folder.display().to_string(),
                                ))
                            },
                        )
                        .text_size(px(11.)),
                    ),
            )
            .child(pack().child(Self::caption(crate::tr("Метка"))).child(name))
            .child(
                label(
                    if self.bad_name() {
                        crate::tr("Введите имя без разделителей пути, до 96 байт")
                    } else {
                        crate::tr("При совпадении имени к папке добавится номер. Готовые файлы сохранятся.")
                    },
                    if self.bad_name() { RED } else { MUTED },
                )
                .ml(px(92.)),
            )
    }
    fn full(&self, cx: &Context<Live>, s: &State) -> Div {
        let mut tabs = pack().w_full().h(px(26.));
        for (i, title) in [
            crate::tr("Формат"),
            crate::tr("Отрезок времени"),
            crate::tr("Каналы"),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                Self::choice(cx, ("export-tab", i), title, false, move |d| d.tab = i)
                    .px(px(10.))
                    .when(i == self.tab, |b| {
                        b.border_t_2()
                            .border_color(dialog_style::accent(0x67b5da))
                            .bg(rgb(0x474747))
                    }),
            );
        }
        let mut main = stack().flex_1().gap(px(5.)).px_1();
        match self.tab {
            0 => main = main.child(self.settings(cx, s)),
            1 => {
                let mut times = stack()
                    .flex_1()
                    .bg(dialog_style::entry(BLACK))
                    .id("export-spans")
                    .overflow_y_scroll();
                let rate = s.snap.session.rate;
                for (i, item) in self.spans.iter().enumerate() {
                    let time = crate::i18n::message(
                        "{}    —    {}      ·    {} отсч.",
                        &[
                            format_args!("{}", clock(item.start.max(0) as u64, rate)),
                            format_args!("{}", clock(item.end as u64, rate)),
                            format_args!("{}", item.end - item.start),
                        ],
                    );
                    times = times.child(
                        Self::choice(
                            cx,
                            ("exp-span", i),
                            item.name.clone(),
                            self.span == i,
                            move |d| d.span = i,
                        )
                        .flex_none()
                        .w_full()
                        .justify_start()
                        .child(div().flex_1())
                        .child(time),
                    );
                }
                main = main
                    .child(label(
                        crate::tr("Выберите отрезок для всех выходных файлов"),
                        MUTED,
                    ))
                    .child(times);
            }
            _ => {
                let mut strips = stack()
                    .flex_1()
                    .bg(dialog_style::entry(BLACK))
                    .id("export-channels")
                    .overflow_y_scroll();
                let midi = self.format == "midi";
                let all: Vec<_> = s
                    .music
                    .console
                    .iter()
                    .filter(|r| can_export(r, midi))
                    .map(|r| r.id.clone())
                    .collect();
                for (i, r) in s
                    .music
                    .console
                    .iter()
                    .filter(|r| can_export(r, midi))
                    .enumerate()
                {
                    let id = r.id.clone();
                    let checked = self.routes.contains(&id);
                    let title = format!("{}    {}", if checked { "✓" } else { "□" }, r.name);
                    strips = strips.child(
                        Self::choice(cx, ("exp-channel", i), title, false, move |d| {
                            d.selection(&id)
                        })
                        .flex_none()
                        .w_full()
                        .justify_start()
                        .child(div().flex_1())
                        .child(if midi {
                            "MIDI  ·  1".into()
                        } else {
                            crate::i18n::message(
                                "Выходы    ×  {}",
                                &[format_args!("{}", r.outputs)],
                            )
                        })
                        .bg(if checked {
                            dialog_style::selected(0x3c7c97)
                        } else {
                            dialog_style::entry(BLACK)
                        })
                        .border_0()
                        .rounded_none()
                        .h(px(19.)),
                    );
                }
                main = main
                    .child(
                        pack()
                            .child(Self::choice(
                                cx,
                                "export-master",
                                if midi {
                                    crate::tr("Очистить")
                                } else {
                                    crate::tr("Мастер")
                                },
                                !self.stems,
                                move |d| {
                                    d.stems = midi;
                                    d.routes.clear()
                                },
                            ))
                            .child(Self::choice(
                                cx,
                                "export-all",
                                if all.len() > 32 {
                                    crate::tr("Первые 32 полосы")
                                } else {
                                    crate::tr("Все полосы")
                                },
                                !self.routes.is_empty() && self.routes == all,
                                move |d| {
                                    d.stems = true;
                                    d.routes = all.iter().take(32).cloned().collect()
                                },
                            ))
                            .child(label(
                                if self.smf_type.is_some() {
                                    crate::tr("    Один файл для выбранных MIDI-выходов, до 32")
                                } else {
                                    crate::tr("    Отдельный файл с выхода каждой отмеченной полосы, до 32")
                                },
                                MUTED,
                            )),
                    )
                    .child(strips);
            }
        }
        let source = if self.stems && self.routes.is_empty() {
            crate::tr("Выберите каналы для стемов").to_owned()
        } else if !self.stems {
            crate::tr("Мастер").to_owned()
        } else if let Some(kind) = self.smf_type {
            crate::i18n::message(
                "SMF {kind}  ·  {} PPQN  ·  выходов {}",
                &[
                    format_args!("{kind}"),
                    format_args!("{}", self.ppqn),
                    format_args!("{}", self.routes.len()),
                ],
            )
        } else {
            format!(
                "{} × {}",
                if self.format == "midi" {
                    crate::tr("Файлы MIDI")
                } else {
                    crate::tr("Стемы")
                },
                self.routes.len()
            )
        };
        stack().flex_1().gap(px(5.)).child(tabs).child(main).child(
            label(
                crate::i18n::message(
                    "{source}    ·    {}    ·    {}    ·    {} отсч.",
                    &[
                        format_args!("{source}"),
                        format_args!("{}", format_name(self.format, self.bits)),
                        format_args!("{}", self.spans[self.span].name),
                        format_args!(
                            "{}",
                            self.spans[self.span].end - self.spans[self.span].start
                        ),
                    ],
                ),
                if self.invalid() { GOLD } else { INK },
            )
            .truncate()
            .bg(dialog_style::panel(0x2e2e2e))
            .px_1()
            .h(px(19.))
            .flex_none(),
        )
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, s: &State) -> Div {
        if let Some(levels) = &self.loudness {
            return self.render_loudness(v, cx, s, levels);
        }
        let transport = &s.snap.session.transport;
        let running = transport.exporting();
        let report = transport
            .export()
            .filter(|_| running || (self.submitted && !v.waiting));
        let done = report.is_some_and(|job| job.state == "finished");
        let (w, _) = v.dimensions;
        let width = (if self.compact { 391.0_f32 } else { 740.0 }).min(w - 16.);
        let height = if self.compact { 135. } else { 330. };
        let offset = v.dialog_offset(width, height, true);
        let mut body = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .when(!running && v.cinema(), |b| {
                b.child(v.dialog_title(cx, crate::tr("Экспорт"), Live::dismiss_export))
            })
            .w(px(width))
            .h(px(height))
            .gap(px(6.))
            .p(px(8.))
            .text_size(px(11.))
            .text_color(rgb(surface(INK)))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(0x161616))
            .rounded(px(4.))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude();
        let mut actions = pack().w_full().h(px(22.));
        if let Some(job) = report {
            let percent = (job.done as f32 / job.total.max(1) as f32).clamp(0., 1.);
            let title = match job.state.as_str() {
                "finished" => crate::i18n::message(
                    "Готово   ·   Файлов {}    ·    {} отсч.",
                    &[
                        format_args!("{}", job.files.len()),
                        format_args!("{}", job.total),
                    ],
                ),
                "cancelled" => crate::tr("Экспорт отменён").into(),
                "running" if job.post => crate::tr("Нормализация и кодирование…").into(),
                "running" if job.format == "midi" => crate::i18n::message(
                    "Экспорт MIDI    ·    {:.0}%",
                    &[format_args!("{:.0}", percent * 100.)],
                ),
                "running" => crate::i18n::message(
                    "Экспорт аудио    ·    {:.0}%",
                    &[format_args!("{:.0}", percent * 100.)],
                ),
                _ => crate::i18n::message(
                    "Ошибка экспорта    ·    {}",
                    &[format_args!(
                        "{}",
                        job.reason
                            .as_deref()
                            .unwrap_or(crate::tr("Проверьте свободное место"))
                    )],
                ),
            };
            body = body
                .child(label(title, if done { GREEN } else { INK }).truncate())
                .child(
                    div()
                        .h(px(6.))
                        .w_full()
                        .bg(dialog_style::entry(BLACK))
                        .child(
                            div()
                                .h_full()
                                .w(relative(percent))
                                .bg(dialog_style::mint(GREEN)),
                        ),
                );
            if let Some(folder) = &job.folder
                && let Some(file) = job.files.first()
            {
                let path = s.model.file.parent().unwrap().join("export").join(folder);
                let full = path.join(file);
                let copy = path.clone();
                body = body.child(label(path.display().to_string(), INK).w_full().truncate());
                if !self.compact {
                    let mut files = stack()
                        .id("files")
                        .overflow_y_scroll()
                        .flex_1()
                        .bg(dialog_style::entry(BLACK))
                        .p_1();
                    for name in &job.files {
                        files = files.child(label(name.clone(), INK).flex_none());
                    }
                    body = body.child(files);
                }
                actions = actions
                    .child(tool(
                        cx,
                        "copy-export",
                        crate::tr("Путь"),
                        false,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                copy.display().to_string(),
                            ))
                        },
                    ))
                    .child(tool(
                        cx,
                        "see-export",
                        crate::tr("Открыть папку"),
                        false,
                        move |_, _, cx| cx.reveal_path(&full),
                    ));
            }
        } else {
            body = body.child(if self.compact {
                self.quick(cx)
            } else {
                self.full(cx, s)
            });
            if !self.compact {
                actions = actions.child(
                    label(
                        if self.submitted {
                            v.status.clone()
                        } else {
                            crate::tr("Перед экспортом изменения сохранятся в рабочей копии").into()
                        },
                        if self.submitted { GOLD } else { MUTED },
                    )
                    .truncate(),
                );
            } else {
                body = body.child(
                    label(
                        if self.submitted {
                            v.status.clone()
                        } else {
                            crate::tr("Перед экспортом рабочая копия сохранится").into()
                        },
                        MUTED,
                    )
                    .truncate(),
                );
            }
        }
        actions = actions.child(div().flex_1());
        if report.is_some() && !running {
            actions = actions.child(Self::choice(
                cx,
                "another-export",
                crate::tr("Настройки"),
                false,
                |d| d.submitted = false,
            ));
        }
        actions = actions.child(
            tool(
                cx,
                "export-cancel",
                if running {
                    crate::tr("Остановить")
                } else if report.is_some() {
                    crate::tr("Закрыть")
                } else {
                    crate::tr("Отмена")
                },
                false,
                |v, _, _| v.dismiss_export(),
            )
            .w(px(90.)),
        );
        if report.is_none() {
            actions = actions.child(
                tool(
                    cx,
                    "export-now",
                    crate::tr("Экспортировать"),
                    false,
                    |v, _, _| v.submit_export(),
                )
                .w(px(118.))
                .when(!self.invalid(), dialog_style::primary)
                .when(!self.invalid(), |b| {
                    b.border_color(dialog_style::mint(0x79b665))
                })
                .when(self.invalid(), |b| b.opacity(0.45)),
            );
        }
        body = body
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(!self.compact && report.is_none(), |b| b.flex_none()),
            )
            .child(actions);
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
            .child(body)
    }
}
impl Live {
    pub(super) fn open_export(&mut self, mode: usize) {
        let Some(s) = self.state.as_ref() else {
            return;
        };
        let transport = &s.snap.session.transport;
        if self.gesture.is_some() || self.arming || s.punch.is_some() || transport.rolling {
            self.status = crate::tr("Перед экспортом остановите транспорт").into();
            return;
        }
        let mut spans = vec![Span {
            name: crate::tr("От начала до конца сессии").into(),
            start: s.snap.session.start,
            end: s.snap.session.end,
        }];
        // Time-only selections (ruler handles, subtitle phrases) carry no
        // route IDs but are still valid master and stem render intervals.
        if let Some((start, end)) = self.edit.range.or(self.edit.selection.timeline) {
            spans.push(Span {
                name: crate::tr("Выделение").into(),
                start,
                end,
            });
        }
        for (start, end) in self.edit.spans() {
            if self.edit.range != Some((start, end)) {
                spans.push(Span {
                    name: crate::i18n::message("Выделение {}", &[format_args!("{}", spans.len())]),
                    start,
                    end,
                })
            }
        }
        if let Some(id) = self.edit.region_id()
            && let Some(r) = s.regions.iter().find(|r| r.id == id)
        {
            spans.push(Span {
                name: crate::tr("Границы области").into(),
                start: r.start,
                end: r.start + r.length,
            });
        }
        let current = usize::from(mode != 0 && mode != 4 && spans.len() > 1);
        for m in &s.music.ranges {
            if m.end > m.frame && m.frame >= 0 && m.end <= s.snap.session.end {
                spans.push(Span {
                    name: m.name.clone(),
                    start: m.frame,
                    end: m.end,
                });
            }
        }
        let midi = mode == 3;
        let routes = if matches!(mode, 2 | 3) {
            s.music
                .console
                .iter()
                .filter(|r| self.selected_lane(&r.id) && can_export(r, midi))
                .take(32)
                .map(|r| r.id.clone())
                .collect()
        } else {
            vec![]
        };
        let mut name = s.model.name.clone();
        if name.len() > 96
            || name.starts_with('.')
            || name.ends_with('.')
            || name
                .chars()
                .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        {
            name = crate::tr("Микс").into();
        }
        self.menu = None;
        self.floating = None;
        self.reset_modal();
        self.export_dialog = Some(Dialog {
            loudness: (mode == 4).then(loudness::Settings::default),
            compact: mode == 0,
            tab: if mode >= 2 { 2 } else { 0 },
            span: current,
            spans,
            routes,
            stems: matches!(mode, 2 | 3),
            format: if midi { "midi" } else { "wav" },
            bits: if mode == 0 { 24 } else { 16 },
            smf_type: None,
            ppqn: 1920,
            dither: mode != 0,
            normalize: false,
            peak: -10,
            label: name,
            typing: false,
            replace: true,
            submitted: false,
        });
    }
    fn submit_export(&mut self) {
        if self.waiting || self.offline || self.closing {
            return;
        }
        let Some(d) = self.export_dialog.as_mut() else {
            return;
        };
        if d.invalid()
            || self
                .state
                .as_ref()
                .is_none_or(|s| s.snap.session.transport.exporting())
        {
            return;
        }
        let plan = d.plan();
        d.typing = false;
        d.submitted = true;
        self.send(Action::Export(Some(plan)));
    }
    fn dismiss_export(&mut self) {
        if self.waiting {
            return;
        }
        if self
            .state
            .as_ref()
            .is_some_and(|s| s.snap.session.transport.exporting())
        {
            self.send(Action::Export(None));
        }
        // The worker may have finished between the last painted meter and
        // this key event. Do not retain an invisible modal over the editor.
        self.export_dialog = None;
    }
    pub(super) fn export_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.export_dialog.as_mut() else {
            return false;
        };
        if d.loudness.is_some() {
            self.loudness_key(k);
            cx.notify();
            return true;
        }
        let launched = d.submitted
            && self
                .state
                .as_ref()
                .is_some_and(|s| s.snap.session.transport.export().is_some());
        match k.key.as_str() {
            "escape" => self.dismiss_export(),
            "enter" | "return" if launched => self.dismiss_export(),
            "enter" | "return" => self.submit_export(),
            _ if launched => {}
            "tab" if d.compact => d.compact = false,
            "tab" => {
                d.tab = (d.tab + if k.modifiers.shift { 2 } else { 1 }) % 3;
                d.typing = false;
            }
            "left" | "right" if d.compact => d.step(true, k.key == "left"),
            "up" | "down" if d.compact || d.tab == 1 => d.step(false, k.key == "up"),
            _ if d.typing => d.input(k, cx),
            _ => {}
        }
        cx.notify();
        true
    }
}
