// SPDX-License-Identifier: GPL-3.0-or-later
mod audio;
pub(super) mod live;
mod model;
mod pcm;
pub(super) mod take;
#[cfg(test)]
mod tests;
mod view;

use audio::Audio;
use daw_lab_audio::media::{self, Result};
use model::Session;
pub(crate) use model::playlist;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) fn run(
    file: &Path,
    output: PathBuf,
    backend: String,
    render: Option<PathBuf>,
    control: Option<Option<String>>,
    input: Option<take::Input>,
) -> Result<()> {
    let session = Session::open(file)?;
    if session.recovery {
        eprintln!("Есть данные восстановления. Читается только сохранённый .ardour")
    }
    let audio = Arc::new(Audio::load(&session));
    eprintln!(
        "{} · {} Гц · дорожек {} · регионов {} · без PCM {}",
        session.name,
        session.rate,
        session.tracks.len(),
        session.regions.len(),
        audio.missing
    );
    if let Some(path) = render {
        let data = audio.mix(&session, None)?;
        let clipped = media::write(&path, &data, session.rate, 0)?;
        eprintln!(
            "Сухая сумма моно без плагинов · {} отсчётов · клиппинг {}",
            data.len(),
            clipped
        );
        return Ok(());
    }
    if !output.is_dir() {
        return Err(crate::tr("Нет каталога для копий").into());
    }
    if input.is_some() {
        if let Some(take::Input::Mic {
            guide: Some(correction),
            ..
        }) = &input
        {
            if backend != "pipewire" || !cfg!(target_os = "linux") {
                return Err(crate::tr(
                    "Синхронная запись пока доступна только через PipeWire в Linux",
                )
                .into());
            }
            if correction.unsigned_abs() > session.rate / 2 {
                return Err(crate::tr("Поправка задержки должна быть в пределах ±0,5 с").into());
            }
        }
        if !input.as_ref().is_some_and(take::Input::bwf) {
            take::host()?;
        }
        if backend == "silent" && matches!(input, Some(take::Input::Mic { .. })) {
            return Err(crate::tr(
                "Для микрофона выберите действующее устройство, например --backend pipewire",
            )
            .into());
        }
        if session.recovery {
            return Err(crate::tr(
                "Есть файл восстановления. Для монтажа откройте без --mic, --overdub и --take",
            )
            .into());
        }
        if output
            .canonicalize()?
            .starts_with(session.file.parent().unwrap())
        {
            return Err(crate::tr("Папка экспорта внутри сессии").into());
        }
    }
    view::run(session, audio, output, backend, control, input)
}
