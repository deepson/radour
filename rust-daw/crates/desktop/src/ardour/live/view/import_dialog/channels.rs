// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

pub(super) const RESET: &str = "Выбор изменён. Каналы снова как в файле. Для разделения нажмите C";

impl Dialog {
    pub(super) fn channel_controls(&self) -> bool {
        !self.checked.is_empty()
            && !self.midi()
            && (!self.audio.active() || matches!(self.audio, Audio::Ready(_)))
    }

    pub(super) fn reset_channels(&mut self) {
        self.width = Width::None;
        if self.channels != Channels::Native {
            self.channels = Channels::Native;
            self.note = RESET.into();
        }
    }

    pub(super) fn step_audio(&mut self, reverse: bool) {
        if matches!(&self.audio, Audio::Ready(p) if p.count() > 1) {
            self.reset_channels();
        }
        self.audio.step(reverse);
    }

    fn set_channels(&mut self, mode: Channels) {
        if !self.channel_controls() {
            return;
        }
        if self.note == RESET {
            self.note.clear();
        }
        if mode == Channels::Split && self.target == 1 {
            self.target = 0;
        }
        self.channels = mode;
    }

    pub(super) fn lane_available(&self) -> bool {
        self.lane.is_some() && self.midi() == self.lane_midi && self.channels != Channels::Split
    }

    pub(super) fn channels_ready(&self) -> bool {
        self.channel_error().is_none()
            && !(self.from_drop && matches!(self.width, Width::Loading(_)))
            && (self.channels == Channels::Native
                || matches!(self.audio, Audio::Ready(_))
                || matches!(self.width, Width::Ready(_)))
    }

    pub(super) fn channel_error(&self) -> Option<&str> {
        if !self.midi()
            && self
                .checked
                .iter()
                .any(|&i| super::midi_path(&self.choices[i]))
        {
            return Some(crate::tr("Выберите отдельно MIDI или аудио"));
        }
        if self.from_drop
            && self.checked.len() > 1
            && !self.audio.active()
            && self.checked.iter().any(|&i| {
                !self.choices[i]
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(importable)
            })
        {
            return Some(crate::tr(
                "Проверьте форматы и имена файлов в наборе. Допускается до 128 байт на имя",
            ));
        }
        if self.quality.is_some()
            && self.pcm()
            && !self.stamped()
            && self.channels == Channels::Native
            && self.checked.iter().any(|&i| !pcm_path(&self.choices[i]))
        {
            return Some(crate::tr(
                "Пересчёт в Rust для целого файла доступен для PCM. Выберите Ardour клавишей Q",
            ));
        }
        let (min, max, total) = match (&self.audio, &self.width) {
            (Audio::Ready(p), _) => {
                let count = p.selected().channels;
                (count, count, usize::from(count))
            }
            (_, Width::Ready(info)) => (info.min, info.max, info.total),
            (_, Width::Error(message)) if self.channels != Channels::Native || self.from_drop => {
                return Some(message);
            }
            _ => {
                if self.channels != Channels::Native
                    && self
                        .checked
                        .iter()
                        .filter_map(|i| self.choices.get(*i))
                        .any(|p| !supported(p))
                {
                    return Some(crate::tr(
                        "Для выбора каналов нужен PCM, FLAC или звук видео. Нажмите 0 для обычного импорта",
                    ));
                }
                return None;
            }
        };
        match self.channels {
            Channels::Native if max > 16 => Some(crate::tr(
                "Слишком много каналов. Выберите один нужный канал",
            )),
            Channels::Native if max > 2 && self.target != 2 => Some(crate::tr(
                "На дорожке до двух каналов. Разделите звук клавишей C или выберите один канал",
            )),
            Channels::Split if total > 16 => Some(crate::tr(
                "После разделения допускается до 16 монофайлов. Уменьшите набор или выберите канал",
            )),
            Channels::Mono(c) if c > min => Some(crate::tr(
                "Выбранного канала нет хотя бы в одном файле. Уменьшите номер",
            )),
            _ => None,
        }
    }

    fn adjust_channel(&mut self, delta: i16) {
        let n = match self.channels {
            Channels::Mono(n) => n.saturating_add_signed(delta),
            _ => 1,
        };
        self.set_channels(Channels::Mono(n.clamp(1, 64)));
    }

    pub(super) fn channel_key(&mut self, key: &str) {
        match key {
            "c" | "с" => self.set_channels(if self.channels == Channels::Split {
                Channels::Native
            } else {
                Channels::Split
            }),
            "0" => self.set_channels(Channels::Native),
            "+" | "=" | "plus" => self.adjust_channel(1),
            "-" | "minus" => self.adjust_channel(-1),
            _ => {
                if let [b'1'..=b'9'] = key.as_bytes() {
                    self.set_channels(Channels::Mono(u16::from(key.as_bytes()[0] - b'0')));
                }
            }
        }
    }

    pub(super) fn channel_row(&self, cx: &Context<Live>) -> Div {
        let mono = match self.channels {
            Channels::Mono(n) => Some(n),
            _ => None,
        };
        let header = match &self.width {
            Width::Loading(_) => crate::tr("Каналы · …").into(),
            Width::Ready(p) if p.min == p.max => {
                crate::i18n::message("Каналы · {}", &[format_args!("{}", p.min)])
            }
            Width::Ready(p) => crate::i18n::message(
                "Каналы · {}–{}",
                &[format_args!("{}", p.min), format_args!("{}", p.max)],
            ),
            _ => crate::tr("Каналы").to_string(),
        };
        let mut row = pack().child(label(header, INK).w(px(116.)));
        for (i, title, mode, on) in [
            (
                0usize,
                crate::tr("Как в файле · 0").into(),
                Channels::Native,
                self.channels == Channels::Native,
            ),
            (
                1,
                crate::tr("Отдельные моно · C").into(),
                Channels::Split,
                self.channels == Channels::Split,
            ),
            (
                2,
                crate::i18n::message("Только канал {}", &[format_args!("{}", mono.unwrap_or(1))]),
                Channels::Mono(mono.unwrap_or(1)),
                mono.is_some(),
            ),
        ] {
            row = row.child(tool(
                cx,
                ("import-channels", i),
                title,
                on,
                move |v, _, _| {
                    if let Some(d) = &mut v.import_dialog {
                        d.set_channels(mode);
                    }
                },
            ));
        }
        for (i, title, delta) in [(0usize, "−", -1), (1, "+", 1)] {
            row = row.child(
                tool(
                    cx,
                    ("import-channel-step", i),
                    title,
                    false,
                    move |v, _, _| {
                        if let Some(d) = &mut v.import_dialog {
                            d.adjust_channel(delta)
                        }
                    },
                )
                .w(px(24.)),
            );
        }
        row.child(label("1–9", MUTED).pl_1())
    }
}

pub(super) enum Width {
    None,
    Loading(Arc<Vec<PathBuf>>),
    Ready(Arc<Preview>),
    Error(String),
}

impl Width {
    pub(super) fn confirmed(&self) -> Option<Arc<Preview>> {
        match self {
            Self::Ready(p) => Some(p.clone()),
            _ => None,
        }
    }
    pub(super) fn status(&self) -> Value {
        match self {
            Self::None => Value::Null,
            Self::Loading(_) => json!({"state":"loading"}),
            Self::Error(e) => json!({"state":"error","error":e}),
            Self::Ready(p) => json!({"state":"ready","min":p.min,"max":p.max,"total":p.total}),
        }
    }
}

impl Dialog {
    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        let mut selected: Vec<_> = self.checked.iter().copied().collect();
        selected.sort_unstable();
        selected
            .into_iter()
            .map(|i| self.choices[i].clone())
            .collect()
    }
    pub(super) fn plan_width(&mut self) {
        if self.checked.is_empty() || self.audio.active() || !matches!(self.width, Width::None) {
            return;
        }
        if self.checked.iter().all(|&i| supported(&self.choices[i])) {
            self.width = Width::Loading(Arc::new(self.selected_paths()));
        }
    }
    pub(super) fn finish_width(
        &mut self,
        token: &Arc<()>,
        request: &Arc<Vec<PathBuf>>,
        result: Result<Preview, String>,
    ) -> bool {
        if !Arc::ptr_eq(&self.token, token) {
            return false;
        }
        self.checking_width = None;
        if let Width::Loading(current) = &self.width
            && Arc::ptr_eq(current, request)
        {
            self.width = match result {
                Ok(info) => Width::Ready(Arc::new(info)),
                Err(message) => Width::Error(message),
            };
        }
        true
    }
}

impl Live {
    pub(super) fn refresh_width(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.import_dialog else {
            return;
        };
        d.plan_width();
        let Width::Loading(request) = &d.width else {
            return;
        };
        if d.checking_width.is_some() {
            return;
        }
        let token = d.token.clone();
        let (rate, start, end) = (d.rate, d.start, d.end);
        let job = jobs::HEADERS.run(cx, Arc::downgrade(request), move |paths| {
            Preview::inspect(paths, rate, start, end).map_err(|e| e.to_string())
        });
        d.checking_width = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.import_dialog
                    && Arc::ptr_eq(&d.token, &token)
                {
                    if let Some((request, result)) = result {
                        d.finish_width(&token, &request, result);
                    } else {
                        d.checking_width = None;
                    }
                    v.refresh_width(cx);
                    cx.notify();
                }
            });
        }));
    }
}
