// SPDX-License-Identifier: GPL-3.0-or-later
//! One explicit audio selection per container. Only the current request
//! can complete, even when the same path is deselected and reselected.
use super::*;
use std::sync::Weak;
use streams::Pick;

#[derive(Default)]
pub(super) enum Audio {
    #[default]
    None,
    Multiple,
    Loading(Arc<PathBuf>),
    Failed(Arc<PathBuf>, String),
    Ready(Pick),
}

impl Audio {
    pub(super) fn active(&self) -> bool {
        !matches!(self, Self::None)
    }
    pub(super) fn can_submit(&self) -> bool {
        matches!(self, Self::None) || matches!(self, Self::Ready(p) if p.selected().supported)
    }
    pub(super) fn confirmed(&self, files: &[PathBuf]) -> Result<Option<Pick>, ()> {
        match (self, files) {
            (Self::None, _) if !files.iter().any(|f| streams::container(f)) => Ok(None),
            (Self::Ready(p), [file]) if p.path() == file && p.selected().supported => {
                Ok(Some(p.clone()))
            }
            _ => Err(()),
        }
    }
    pub(super) fn step(&mut self, reverse: bool) {
        if let Self::Ready(p) = self {
            p.step(reverse);
        }
    }
    fn error(&self) -> Option<&str> {
        match self {
            Self::Multiple => Some(crate::tr(
                "Для выбора звуковой дорожки отметьте только один контейнер",
            )),
            Self::Failed(_, e) => Some(e.as_str()),
            Self::Ready(p) if !p.selected().supported => Some(crate::tr(
                "Кодек не поддерживается. Выберите другую дорожку",
            )),
            _ => None,
        }
    }
    pub(super) fn status(&self) -> Value {
        let state = match self {
            Self::None => return Value::Null,
            Self::Multiple => "multiple",
            Self::Loading(_) => "loading",
            Self::Failed(..) => "error",
            Self::Ready(p) => {
                let t = p.selected();
                return json!({"state":"ready","count":p.count(),"index":t.index,"language":t.language,
                    "title":t.title,"codec":t.codec,"rate":t.rate,"channels":t.channels,
                    "start_frames":t.start_frames,"supported":t.supported,"error":self.error()});
            }
        };
        json!({"state":state,"count":0,"index":null,"error":self.error()})
    }
    pub(super) fn row(&self, cx: &Context<Live>) -> Div {
        let row = pack().h(px(21.)).w_full().min_w_0();
        let Self::Ready(p) = self else {
            return row.child(
                label(
                    self.error()
                        .unwrap_or(crate::tr("Проверяю звуковые дорожки…"))
                        .to_owned(),
                    if self.error().is_some() { GOLD } else { MUTED },
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            );
        };
        let t = p.selected();
        let text = crate::i18n::message(
            "#{}  ·  {}  ·  {} кан.  ·  {} Гц  ·  {}  ·  {}",
            &[
                format_args!("{}", t.index),
                format_args!("{}", t.codec),
                format_args!("{}", t.channels),
                format_args!("{}", t.rate),
                format_args!(
                    "{}",
                    t.language.as_deref().unwrap_or(crate::tr("Язык не указан"))
                ),
                format_args!(
                    "{}",
                    t.title.as_deref().unwrap_or(crate::tr("Без названия"))
                ),
            ],
        );
        row.child(tool(
            cx,
            "import-stream",
            crate::i18n::message(
                "Звук {}/{} · A",
                &[
                    format_args!("{}", p.position() + 1),
                    format_args!("{}", p.count()),
                ],
            ),
            true,
            |v, _, _| {
                if let Some(d) = &mut v.import_dialog {
                    d.step_audio(false);
                }
            },
        ))
        .child(
            label(text, if t.supported { INK } else { GOLD })
                .flex_1()
                .min_w_0()
                .truncate(),
        )
    }
    pub(super) fn hint(&self) -> &str {
        match self {
            Self::Failed(..) => crate::tr(
                "Проверьте файл и поддержку fd: в FFmpeg и ffprobe. Снимите отметку для повтора",
            ),
            Self::Multiple => crate::tr("Снимите лишние отметки пробелом или щелчком"),
            Self::Ready(p) if !p.selected().supported => {
                crate::tr("Кодек не поддерживается. Выберите другую дорожку клавишей A")
            }
            _ => crate::tr(
                "A / Shift+A  ·  Сменить звук     WAV float  ·  Без сдвига по времени видео",
            ),
        }
    }
}

impl Dialog {
    fn select_audio(&mut self) {
        let path = self
            .checked
            .iter()
            .filter_map(|i| self.choices.get(*i))
            .find(|p| streams::container(p));
        let Some(path) = path else {
            self.audio = Audio::None;
            return;
        };
        if self.checked.len() != 1 {
            self.audio = Audio::Multiple;
            return;
        }
        let same = match &self.audio {
            Audio::Loading(old) | Audio::Failed(old, _) => old.as_ref() == path,
            Audio::Ready(p) => p.path() == path,
            _ => false,
        };
        if !same {
            self.audio = Audio::Loading(Arc::new(path.clone()));
        }
    }
    fn plan_probe(&mut self) -> Option<Weak<PathBuf>> {
        self.select_audio();
        match &self.audio {
            Audio::Loading(request) if self.probing.is_none() => Some(Arc::downgrade(request)),
            _ => None,
        }
    }

    fn finish_probe(&mut self, request: &Arc<PathBuf>, result: Result<Pick, String>) {
        self.probing = None;
        if let Audio::Loading(current) = &self.audio
            && Arc::ptr_eq(current, request)
        {
            self.audio = match result {
                Ok(p) => Audio::Ready(p),
                Err(message) => Audio::Failed(request.clone(), message),
            };
        }
    }
}

impl Live {
    pub(super) fn refresh_audio(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.import_dialog else {
            return;
        };
        let Some(request) = d.plan_probe() else {
            return;
        };
        let token = d.token.clone();
        let job = jobs::VIDEO.run(cx, request, |path| {
            Pick::probe(path).map_err(|e| e.to_string())
        });
        // The dialog owns the task. Dropping it cancels any queued job, and
        // repeated marks replace only the pending path stored in Audio.
        d.probing = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.import_dialog
                    && Arc::ptr_eq(&d.token, &token)
                {
                    if let Some((request, result)) = result {
                        d.finish_probe(&request, result);
                    } else {
                        d.probing = None;
                    }
                    v.refresh_audio(cx);
                    cx.notify();
                }
            });
        }));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
