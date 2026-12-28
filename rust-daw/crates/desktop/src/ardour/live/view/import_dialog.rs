// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio import uses session-relative files only when invoked remotely.
//! The picker and native DnD are local capabilities.
use super::super::import_audio::{
    Batch, MidiOptions, MidiPreview, allowed as importable,
    channels::{Channels, Preview, supported},
    midi_info, midi_path, pcm_path, streams,
};
use super::*;

use daw_lab_audio::wave::resample::Quality;
mod audio;
mod bwf;
mod channels;
mod jobs;
mod midi;
use audio::Audio;
use channels::Width;

pub(super) struct Dialog {
    token: Arc<()>,
    choices: Vec<PathBuf>,
    checked: HashSet<usize>,
    cursor: usize,
    lane: Option<(String, String)>,
    target: usize,
    lane_midi: bool,
    options: MidiOptions,
    quality: Option<Quality>,
    summary: String,
    inspected: Option<Arc<PathBuf>>,
    midi_views: Vec<Arc<MidiPreview>>,
    inspecting: Option<Task<()>>,
    picking: Option<Arc<()>>,
    audio: Audio,
    channels: Channels,
    width: Width,
    checking_width: Option<Task<()>>,
    probing: Option<Task<()>>,
    start: i64,
    end: i64,
    rate: u32,
    head: i64,
    context: bool,
    origin: bool,
    stamped: bool,
    relative: bool,
    from_drop: bool,
    note: String,
}

impl Dialog {
    fn midi(&self) -> bool {
        if self.checked.is_empty() {
            return self.choices.get(self.cursor).is_some_and(|p| midi_path(p));
        }
        self.checked
            .iter()
            .all(|i| self.choices.get(*i).is_some_and(|p| midi_path(p)))
    }
    fn dest(&self) -> String {
        match (self.target, &self.lane) {
            (1, Some((id, _))) if self.lane_available() => id.clone(),
            (2, _) => "sources".into(),
            _ => "new".into(),
        }
    }
    fn at(&self) -> i64 {
        if self.origin { self.start } else { self.head }
    }
    fn stamped(&self) -> bool {
        self.stamped && self.target != 2 && self.pcm()
    }
    fn pcm(&self) -> bool {
        !self.midi() && !self.audio.active()
    }
    pub fn status(&self) -> Value {
        let (mode, channel) = match self.channels {
            Channels::Native => ("native", None),
            Channels::Split => ("split", None),
            Channels::Mono(n) => ("mono", Some(n)),
        };
        let quality = match self.quality.filter(|_| !self.audio.active()) {
            Some(Quality::Standard) => "standard",
            Some(Quality::High) => "high",
            None => "native",
        };
        json!({
            "files": self.choices.len(), "checked": self.checked.len(), "track": self.dest(),
            "bwf_relative": self.anchor().is_some(), "bwf_anchor": self.anchor(), "from_drop": self.from_drop,
            "bwf_preview": self.placement().status(), "bwf": self.stamped(), "at": (!self.stamped()).then(|| self.at()),
            "midi": self.midi(), "stream": self.audio.status(), "quality": quality,
            "channel_mode": mode, "channel": channel, "channel_error": self.channel_error(),
            "channel_probe": self.width.status(),
            "summary": self.summary, "split": self.options.split,
            "instrument": if self.options.bare { "none" } else { "reasonable" }
        })
    }
    fn mark(&mut self, i: usize) {
        if i >= self.choices.len() {
            return;
        }
        self.cursor = i;
        let count = self.checked.len();
        if !self.checked.remove(&i) && self.checked.len() < 16 {
            self.checked.insert(i);
        }
        if count != self.checked.len() {
            if count > self.checked.len() {
                self.forget_midi(i);
            }
            self.picking = None;
            self.reset_channels();
        }
    }
    pub fn draw(&self, v: &Live, cx: &Context<Live>) -> Div {
        let mut list = stack()
            .h(px(208.))
            .p_1()
            .bg(dialog_style::entry(BLACK))
            .overflow_hidden();
        let top = self.cursor.saturating_sub(8);
        for (i, p) in self.choices.iter().enumerate().skip(top).take(9) {
            let text = p.file_name().unwrap_or_default().to_string_lossy();
            let checked = self.checked.contains(&i);
            list = list.child(
                pack()
                    .w_full()
                    .h(px(22.))
                    .flex_none()
                    .when(i == self.cursor, |b| b.bg(dialog_style::selected(0x345874)))
                    .child(
                        label(
                            if checked { "✓" } else { "□" },
                            if checked { GOLD } else { MUTED },
                        )
                        .text_center()
                        .whitespace_nowrap()
                        .w(px(23.)),
                    )
                    .child(label(text.to_string(), INK).flex_1().min_w_0().truncate())
                    .cursor_pointer()
                    .hover(|b| b.bg(dialog_style::hover(0x3e596c)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            if let Some(d) = &mut v.import_dialog {
                                d.mark(i);
                            }
                            v.refresh_import(cx);
                            cx.notify()
                        }),
                    ),
            );
        }
        let count = self.checked.len();
        let placement = self.placement();
        let submit =
            count > 0 && self.audio.can_submit() && self.channels_ready() && placement.can_submit();
        let choices = self.choices.len();
        let cursor = if choices == 0 { 0 } else { self.cursor + 1 };
        if choices == 0 {
            list = list
                .justify_center()
                .items_center()
                .when_some(dialog_style::current(), |b, c| {
                    b.rounded(px(6.))
                        .gap_1()
                        .child(cinema::glyph("folder", c.accent, 26.))
                })
                .child(
                    label(crate::tr("Перетащите сюда аудио, видео или MIDI"), INK)
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(label(
                    crate::tr(
                        "Можно выбрать файлы через «Обзор» или из папки Import рядом с сессией",
                    ),
                    MUTED,
                ));
        }
        let list = list.on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
            cx.stop_propagation();
            if let Some(d) = &mut v.import_dialog {
                let y = f32::from(e.delta.pixel_delta(px(22.)).y);
                d.move_by(if y > 0. { -3 } else { 3 });
                v.refresh_import(cx);
                cx.notify()
            }
        }));
        let mut target = pack().child(label(crate::tr("Добавить файлы"), INK).w(px(116.)));
        for (i, title) in [
            crate::tr("Новые дорожки").to_string(),
            self.lane
                .as_ref()
                .map(|(_, n)| {
                    if self.stamped() {
                        crate::i18n::message("По меткам · {n}", &[format_args!("{n}")])
                    } else {
                        crate::i18n::message("Подряд · {n}", &[format_args!("{n}")])
                    }
                })
                .unwrap_or_default(),
            crate::tr("Только источники").into(),
        ]
        .into_iter()
        .enumerate()
        {
            if title.is_empty() || i == 1 && !self.lane_available() {
                continue;
            }
            target = target.child(
                tool(
                    cx,
                    ("import-dest", i),
                    title,
                    self.target == i,
                    move |v, _, _| {
                        if let Some(d) = &mut v.import_dialog {
                            d.target = i;
                        }
                    },
                )
                .max_w(px(197.))
                .truncate(),
            );
        }
        let placement_hint = placement.hint(&self.note);
        let hint = if let Some(message) = self.channel_error() {
            message
        } else if !self.channels_ready() {
            crate::tr("Проверяю число каналов…")
        } else if let Some(text) = placement_hint.as_deref() {
            text
        } else if self.audio.active() && self.note.is_empty() {
            self.audio.hint()
        } else if self.quality.is_some() && !self.midi() && self.note.is_empty() {
            crate::tr(
                "Другие частоты → WAV float  ·  Из BWF сохраняется только время  ·  Q меняет режим",
            )
        } else if self.note.is_empty() {
            crate::tr("Копирование в сессию  ·  до 16 файлов и 2 ГиБ  ·  ↑↓  Пробел  Tab  Enter")
        } else {
            &self.note
        };
        let offset = v.dialog_offset(
            630.,
            if self.channel_controls() { 455. } else { 430. },
            true,
        );
        let panel = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .child(v.dialog_title(cx, crate::tr("Импорт аудио и MIDI"), |v| {
                v.import_dialog = None
            }))
            .p_2()
            .gap_1()
            .w(px(630.))
            .rounded(px(4.))
            .when_some(dialog_style::current(), |b, _| b.rounded_b(px(7.)))
            .shadow_lg()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .child(
                pack()
                    .child(label(crate::tr("Файлы для импорта"), INK).flex_1())
                    .child(label(
                        crate::i18n::message(
                            "{cursor} / {choices}   ·   Выбрано {count}   ",
                            &[
                                format_args!("{cursor}"),
                                format_args!("{choices}"),
                                format_args!("{count}"),
                            ],
                        ),
                        MUTED,
                    ))
                    .child(tool(
                        cx,
                        "import-pick",
                        crate::tr("Обзор файлов…"),
                        false,
                        |v, _, cx| v.pick_audio(cx),
                    )),
            )
            .child(list)
            .child(target)
            .when(self.channel_controls(), |b| b.child(self.channel_row(cx)))
            .when(self.audio.active(), |b| b.child(self.audio.row(cx)))
            .when(self.pcm(), |b| {
                let mut row = pack().child(label(crate::tr("Частота · Q"), INK).w(px(116.)));
                for (i, (quality, title)) in [
                    (None, "Ardour"),
                    (Some(Quality::Standard), crate::tr("Rust · стандарт")),
                    (Some(Quality::High), crate::tr("Rust · высокая")),
                ]
                .into_iter()
                .enumerate()
                {
                    row = row.child(tool(
                        cx,
                        ("import-quality", i),
                        title,
                        self.quality == quality,
                        move |v, _, _| {
                            if let Some(d) = &mut v.import_dialog {
                                d.quality = quality;
                            }
                        },
                    ));
                }
                b.child(row)
            })
            .when(self.midi(), |b| {
                b.child(
                    label(self.summary.clone(), INK)
                        .truncate()
                        .text_size(px(11.))
                        .h(px(17.)),
                )
                .child(
                    pack()
                        .child(label("MIDI", INK).w(px(116.)))
                        .when(self.target == 0, |b| {
                            b.child(tool(
                                cx,
                                "smf-synth",
                                if self.options.bare {
                                    crate::tr("Без инструмента")
                                } else {
                                    "ACE Reasonable Synth"
                                },
                                !self.options.bare,
                                |v, _, _| {
                                    if let Some(d) = &mut v.import_dialog {
                                        d.options.bare = !d.options.bare
                                    }
                                },
                            ))
                        })
                        .child(tool(
                            cx,
                            "smf-split",
                            crate::tr("Разделить по каналам"),
                            self.options.split,
                            |v, _, _| {
                                if let Some(d) = &mut v.import_dialog {
                                    d.options.split = !d.options.split
                                }
                            },
                        ))
                        .child(label(crate::tr("Темп и размер сессии сохраняются"), MUTED).pl_1()),
                )
            })
            .when(self.target != 2, |b| {
                b.child(
                    pack()
                        .child(label(crate::tr("Куда вставить"), INK).w(px(116.)))
                        .child(tool(
                            cx,
                            "import-session",
                            crate::tr("С начала"),
                            self.origin && (!self.stamped() || self.relative),
                            |v, _, _| {
                                if let Some(d) = &mut v.import_dialog {
                                    d.set_point(true)
                                }
                            },
                        ))
                        .child(tool(
                            cx,
                            "import-head",
                            format!(
                                "{} · {}",
                                if self.context {
                                    crate::tr("Точка")
                                } else {
                                    crate::tr("Головка")
                                },
                                self.head
                            ),
                            !self.origin && (!self.stamped() || self.relative),
                            |v, _, _| {
                                if let Some(d) = &mut v.import_dialog {
                                    d.set_point(false)
                                }
                            },
                        ))
                        .when(self.pcm(), |b| {
                            b.child(tool(
                                cx,
                                "import-bwf",
                                "BWF · B",
                                self.stamped() && !self.relative,
                                |v, _, _| {
                                    if let Some(d) = &mut v.import_dialog {
                                        d.toggle_bwf(false);
                                    }
                                },
                            ))
                            .child(tool(
                                cx,
                                "import-bwf-offset",
                                crate::tr("BWF от точки · Shift+B"),
                                self.anchor().is_some(),
                                |v, _, _| {
                                    if let Some(d) = &mut v.import_dialog {
                                        d.toggle_bwf(true);
                                    }
                                },
                            ))
                        }),
                )
            })
            .child(
                label(
                    hint.to_owned(),
                    if self.note.is_empty()
                        && self.channel_error().is_none()
                        && !matches!(placement, bwf::Placement::Error(_))
                    {
                        MUTED
                    } else {
                        GOLD
                    },
                )
                .text_size(px(11.))
                .truncate(),
            )
            .child(
                pack()
                    .justify_end()
                    .child(tool(
                        cx,
                        "import-cancel",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.import_dialog = None,
                    ))
                    .child(
                        tool(
                            cx,
                            "import-do",
                            crate::tr("Импортировать"),
                            submit,
                            |v, _, cx| v.confirm_import(cx),
                        )
                        .when(submit, dialog_style::primary),
                    ),
            )
            .drag_over::<ExternalPaths>(|b, _, _, _| b.border_color(dialog_style::accent(GOLD)))
            .on_drop(cx.listener(|v, item: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                if let Some(d) = &mut v.import_dialog {
                    d.replace(item.paths().to_vec(), true);
                    v.refresh_import(cx);
                }
                cx.notify();
            }));
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(panel)
    }
    fn move_by(&mut self, step: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(step)
            .min(self.choices.len().saturating_sub(1));
    }
    fn begin_picker(&mut self) -> Option<Arc<()>> {
        if self.picking.is_some() {
            return None;
        }
        let ticket = Arc::new(());
        self.picking = Some(ticket.clone());
        Some(ticket)
    }
    fn finish_picker(&mut self, ticket: &Arc<()>) -> bool {
        self.picking
            .take_if(|pending| Arc::ptr_eq(pending, ticket))
            .is_some()
    }
    fn receive_drop(&mut self, paths: Vec<PathBuf>, lane: Option<(String, String)>, at: i64) {
        self.replace(paths, true);
        self.from_drop = true;
        self.context = true;
        self.head = at;
        self.origin = false;
        self.stamped = false;
        self.relative = false;
        self.target = usize::from(lane.is_some());
        if lane.is_some() {
            self.lane = lane;
            self.lane_midi = false;
        }
    }
    fn replace(&mut self, paths: Vec<PathBuf>, select: bool) {
        self.picking = None;
        self.inspected = None;
        self.midi_views.clear();
        self.summary.clear();
        self.note.clear();
        self.reset_channels();
        self.audio = Audio::None;
        self.choices = paths;
        self.checked.clear();
        if select {
            if self.choices.len() > 16 {
                self.note = crate::tr("Отметьте не более 16 файлов").into()
            } else {
                self.checked.extend(0..self.choices.len())
            }
        }
        self.cursor = 0;
    }
}

impl Live {
    fn refresh_import(&mut self, cx: &mut Context<Self>) {
        self.refresh_audio(cx);
        self.refresh_width(cx);
        let Some(d) = &mut self.import_dialog else {
            return;
        };
        if d.target == 1 && !d.lane_available() {
            d.target = 0;
        }
        self.refresh_midi(cx);
    }
    pub(super) fn can_import(&self) -> bool {
        !self.waiting
            && !self.arming
            && self.adjusting.is_none()
            && self.gesture.is_none()
            && self.state.as_ref().is_some_and(|s| {
                s.punch.is_none()
                    && (s.snap.session.transport.stopped || s.snap.session.transport.rolling)
                    && !s.snap.session.transport.record_enabled
                    && !s.snap.session.transport.exporting()
            })
    }
    pub(super) fn import_here(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.menu_sample else { return };
        self.open_import(cx);
        if let Some(d) = self.import_dialog.as_mut()
            && d.lane.is_some()
        {
            d.target = 1;
            d.origin = false;
            d.context = true;
            d.head = at.max(0);
        }
    }
    pub(super) fn open_import(&mut self, cx: &mut Context<Self>) {
        self.show_import(true, cx);
    }
    fn show_import(&mut self, inbox: bool, cx: &mut Context<Self>) {
        self.reset_modal();
        if !self.can_import() {
            self.status = crate::tr("Завершите запись, экспорт или правку перед импортом").into();
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let lane = s.music.console.iter().find(|r| {
            r.id == self.selected && (r.midi_track || s.model.tracks.iter().any(|t| t.id == r.id))
        });
        let lane_midi = lane.is_some_and(|r| r.midi_track);
        let lane = lane.map(|r| (r.id.clone(), r.name.clone()));
        let token = Arc::new(());
        self.import_dialog = Some(Dialog {
            token: token.clone(),
            choices: vec![],
            checked: HashSet::new(),
            cursor: 0,
            lane,
            target: 0,
            options: MidiOptions::default(),
            quality: None,
            summary: String::new(),
            inspected: None,
            midi_views: Vec::new(),
            inspecting: None,
            picking: None,
            audio: Audio::None,
            channels: Channels::Native,
            width: Width::None,
            checking_width: None,
            probing: None,
            lane_midi,
            start: s.snap.session.start,
            end: s.snap.session.end,
            rate: s.snap.session.rate,
            head: s.snap.session.transport.sample,
            context: false,
            origin: true,
            stamped: false,
            relative: false,
            from_drop: false,
            note: String::new(),
        });
        if !inbox {
            return;
        }
        let file = s.model.file.clone();
        let task =
            cx.background_spawn(async move { streams::inbox(&file).map_err(|e| e.to_string()) });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.import_dialog
                    && Arc::ptr_eq(&token, &d.token)
                    && d.choices.is_empty()
                {
                    match list {
                        // An initial list can arrive while a picker is open.
                        // It must not invalidate that newer user request.
                        Ok(paths) => d.choices = paths,
                        Err(e) => d.note = e,
                    }
                    v.refresh_import(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn pick_audio(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.import_dialog.as_mut().and_then(Dialog::begin_picker) else {
            return;
        };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(crate::tr("Выбрать аудио, видео или MIDI").into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = picker.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.import_dialog
                    && d.finish_picker(&ticket)
                {
                    match paths {
                        Ok(Ok(Some(files))) => d.replace(files, true),
                        Ok(Ok(None)) => (),
                        _ => {
                            d.note =
                                crate::tr("Окно выбора недоступно. Перетащите файлы сюда").into()
                        }
                    }
                    v.refresh_import(cx);
                    cx.notify();
                }
            });
        })
        .detach()
    }
    fn subtitles(paths: &[PathBuf]) -> bool {
        matches!(paths, [file] if file.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(super::super::cues::allowed))
    }
    pub(super) fn drop_audio(
        &mut self,
        paths: &[PathBuf],
        track: String,
        at: i64,
        cx: &mut Context<Self>,
    ) {
        if Self::subtitles(paths) {
            self.stage_subtitles(paths);
            return;
        }
        if !(1..=16).contains(&paths.len()) {
            self.status = crate::tr("Перетащите от 1 до 16 файлов за раз").into();
            return;
        }
        if paths.len() > 1 && !paths.iter().all(|p| midi_path(p)) {
            let lane = self.state.as_ref().and_then(|s| {
                s.music
                    .console
                    .iter()
                    .find(|r| {
                        r.id == track
                            && !r.midi_track
                            && s.model.tracks.iter().any(|t| t.id == r.id)
                    })
                    .map(|r| (r.id.clone(), r.name.clone()))
            });
            if track != "new" && lane.is_none() {
                self.status = crate::tr("Дорожка недоступна для импорта аудио").into();
                return;
            }
            self.show_import(false, cx);
            if let Some(d) = &mut self.import_dialog {
                d.receive_drop(paths.to_vec(), lane, at);
                self.refresh_import(cx);
                cx.notify();
            }
            return;
        }
        if !self.can_import() {
            self.status = crate::tr("Завершите запись, экспорт или правку перед импортом").into();
            return;
        }
        self.import_files(Batch {
            files: paths.to_vec(),
            stamped: false,
            relative: false,
            quality: None,
            midi: None,
            midi_views: Vec::new(),
            stream: None,
            channels: Channels::Native,
            preview: None,
            track,
            at,
        })
    }
    fn import_files(&mut self, batch: Batch) {
        self.status = if let Some(stream) = &batch.stream {
            crate::i18n::message(
                "Извлекаю звуковую дорожку #{}…",
                &[format_args!("{}", stream.selected().index)],
            )
        } else {
            crate::tr("Копирую файлы в рабочую сессию…").into()
        };
        self.send(Action::Import(batch))
    }
    fn confirm_import(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.import_dialog else { return };
        if d.checked.is_empty() {
            self.pick_audio(cx);
            return;
        }
        if !d.channels_ready() || !d.placement().can_submit() {
            return;
        }
        let channels = d.channels;
        let track = d.dest();
        let at = d.at();
        let files = d.selected_paths();
        let stamped = d.stamped();
        let relative = d.anchor().is_some();
        // Preserve the inspected object even for ordinary placement.
        // A pending probe need not delay a plain Ctrl+I import.
        let preview = d.width.confirmed();
        let midi = d.midi().then_some(d.options);
        let midi_views = d.chosen_midi(&files);
        // Never send a container through the legacy first-track path on error.
        let Ok(stream) = d.audio.confirmed(&files) else {
            return;
        };
        let quality = if d.pcm() { d.quality } else { None };
        if !self.can_import() {
            self.status = crate::tr("Завершите запись, экспорт или правку перед импортом").into();
            return;
        }
        self.import_dialog = None;
        if Self::subtitles(&files) {
            self.stage_subtitles(&files);
            return;
        }
        self.import_files(Batch {
            files,
            track,
            at,
            midi,
            midi_views,
            quality,
            stamped,
            relative,
            stream,
            channels,
            preview,
        });
    }
    pub(super) fn import_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(d) = &mut self.import_dialog else {
            return false;
        };
        match k.key.as_str() {
            "escape" => self.import_dialog = None,
            "up" => d.move_by(-1),
            "down" => d.move_by(1),
            "pageup" => d.move_by(-9),
            "pagedown" => d.move_by(9),
            "home" => d.cursor = 0,
            "end" => d.cursor = d.choices.len().saturating_sub(1),
            "space" => d.mark(d.cursor),
            "a" | "ф" if !k.modifiers.control => d.step_audio(k.modifiers.shift),
            "q" | "й" if d.pcm() && !k.modifiers.control => {
                d.quality = match d.quality {
                    None => Some(Quality::Standard),
                    Some(Quality::Standard) => Some(Quality::High),
                    Some(Quality::High) => None,
                };
            }
            "s" | "ы" if d.midi() => d.options.split = !d.options.split,
            "i" | "ш" if d.midi() && d.target == 0 => d.options.bare = !d.options.bare,
            "left" | "right" => d.set_point(!d.origin),
            "tab" => {
                let step = if k.modifiers.shift { 2 } else { 1 };
                d.target = (d.target + step) % 3;
                if d.target == 1 && !d.lane_available() {
                    d.target = (d.target + step) % 3
                }
            }
            "enter" => self.confirm_import(cx),
            "o" | "щ" if k.modifiers.control => self.pick_audio(cx),
            key if !k.modifiers.control && !k.modifiers.alt => d.audio_key(key, k.modifiers.shift),
            _ => (),
        }
        self.refresh_import(cx);
        cx.notify();
        true
    }
}
