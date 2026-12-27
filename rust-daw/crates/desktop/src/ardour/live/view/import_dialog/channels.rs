// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const RESET: &str = "Выбор изменён. Каналы снова как в файле. Для разделения нажмите C";

impl Dialog {
    pub(super) fn channel_controls(&self) -> bool {
        !self.checked.is_empty()
            && !self.midi()
            && (!self.audio.active() || matches!(self.audio, Audio::Ready(_)))
    }

    pub(super) fn reset_channels(&mut self) {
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

    pub(super) fn channel_error(&self) -> Option<&'static str> {
        if let Audio::Ready(p) = &self.audio {
            let count = p.selected().channels;
            return match self.channels {
                Channels::Native if count > 16 || count > 2 && self.target != 2 => Some(
                    "На дорожке до двух каналов. Разделите звук клавишей C или выберите один канал",
                ),
                Channels::Split if count > 16 => {
                    Some("Для разделения доступно до 16 каналов. Выберите один канал")
                }
                Channels::Mono(c) if c > count => {
                    Some("Такого канала нет. Выберите номер в пределах числа каналов")
                }
                _ => None,
            };
        }
        if self.channels != Channels::Native
            && self
                .checked
                .iter()
                .filter_map(|i| self.choices.get(*i))
                .any(|p| !supported(p))
        {
            return Some(
                "Для выбора каналов нужен PCM, FLAC или звук видео. Нажмите 0 для обычного импорта",
            );
        }
        None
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
        let mut row = pack().child(label("Каналы", INK).w(px(116.)));
        for (i, title, mode, on) in [
            (
                0usize,
                "Как в файле · 0".into(),
                Channels::Native,
                self.channels == Channels::Native,
            ),
            (
                1,
                "Отдельные моно · C".into(),
                Channels::Split,
                self.channels == Channels::Split,
            ),
            (
                2,
                format!("Только канал {}", mono.unwrap_or(1)),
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
