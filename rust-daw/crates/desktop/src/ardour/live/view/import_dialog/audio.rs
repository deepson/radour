// SPDX-License-Identifier: GPL-3.0-or-later
//! One explicit audio selection per container. Only the current request
//! can complete, even when the same path is deselected and reselected.
use super::*;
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
            Self::Multiple => Some("Для выбора звуковой дорожки отметьте только один контейнер"),
            Self::Failed(_, e) => Some(e.as_str()),
            Self::Ready(p) if !p.selected().supported => {
                Some("Кодек не поддерживается. Выберите другую дорожку")
            }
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
                        .unwrap_or("Проверяю звуковые дорожки…")
                        .to_owned(),
                    if self.error().is_some() { GOLD } else { MUTED },
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            );
        };
        let t = p.selected();
        let text = format!(
            "#{}  ·  {}  ·  {} кан.  ·  {} Гц  ·  {}  ·  {}",
            t.index,
            t.codec,
            t.channels,
            t.rate,
            t.language.as_deref().unwrap_or("Язык не указан"),
            t.title.as_deref().unwrap_or("Без названия")
        );
        row.child(tool(
            cx,
            "import-stream",
            format!("Звук {}/{} · A", p.position() + 1, p.count()),
            true,
            |v, _, _| {
                if let Some(d) = &mut v.import_dialog {
                    d.audio.step(false);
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
            Self::Failed(..) => {
                "Проверьте файл и поддержку fd: в FFmpeg и ffprobe. Снимите отметку для повтора"
            }
            Self::Multiple => "Снимите лишние отметки пробелом или щелчком",
            Self::Ready(p) if !p.selected().supported => {
                "Кодек не поддерживается. Выберите другую дорожку клавишей A"
            }
            _ => "A / Shift+A  ·  Сменить звук     WAV float  ·  Без сдвига по времени видео",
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
    fn finish_probe(&mut self, request: &Arc<PathBuf>, result: Result<Pick, String>) {
        self.probing = false;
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
        d.select_audio();
        // Keep only the newest selection queued when marks change rapidly.
        let Audio::Loading(request) = &d.audio else {
            return;
        };
        if d.probing {
            return;
        }
        d.probing = true;
        let token = d.token.clone();
        let request = request.clone();
        let job = cx.background_spawn(async move {
            let result = Pick::probe(&request).map_err(|e| e.to_string());
            (request, result)
        });
        cx.spawn(async move |this, cx| {
            let (request, result) = job.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.import_dialog
                    && Arc::ptr_eq(&d.token, &token)
                {
                    d.finish_probe(&request, result);
                    v.refresh_audio(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
