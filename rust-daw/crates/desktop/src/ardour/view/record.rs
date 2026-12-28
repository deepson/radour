// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::ardour::take::{self, Input};
use daw_lab_audio::capture::{Capture, Guide, peak_step};

pub(super) enum Recording {
    Preparing {
        mix: Receiver<DawResult<(Guide, Vec<f32>)>>,
        at: u64,
    },
    Active {
        stream: Box<Capture>,
        peaks: Vec<f32>,
        path: PathBuf,
        at: u64,
    },
}

impl Editor {
    fn open_input(&mut self, at: u64, guide: Option<(Guide, Vec<f32>)>) {
        let (guide, peaks) = guide.map_or((None, vec![]), |(g, p)| (Some(g), p));
        let start = || -> DawResult<_> {
            let dir = tempfile::Builder::new()
                .prefix("take-")
                .tempdir_in(&self.output)?;
            let path = dir.path().join("input.wav");
            let stream = if let Some(g) = guide {
                Capture::overdub(self.session.rate, &path, g)?
            } else {
                Capture::start(&self.capture_backend, self.session.rate, &path)?
            };
            let _ = dir.keep();
            Ok((stream, path))
        };
        match start() {
            Ok((stream, path)) => {
                eprintln!("Вход   ·   {}", path.display());
                self.recording = Some(Recording::Active {
                    stream: Box::new(stream),
                    peaks,
                    path,
                    at,
                })
            }
            Err(e) => {
                self.status =
                    crate::i18n::message("Вход не запущен   ·   {e}", &[format_args!("{e}")])
            }
        }
    }

    pub(super) fn take_action(&mut self) {
        if self.importing.is_some() || self.saving.is_some() || self.confirm {
            return;
        }
        self.stop();
        let at = self.pos();
        if let Some(Recording::Active { stream, .. }) = &self.recording {
            stream.request_stop();
        }
        let s = self.session.clone();
        let output = self.output.clone();
        if let Some(task) = self.recording.take() {
            let Recording::Active {
                stream, path, at, ..
            } = task
            else {
                self.status = crate::tr("Подготовка отменена. Вход не включался").into();
                return;
            };
            self.seek(at);
            self.last_copy = Some(path.clone());
            let bwf = self.input.as_ref().is_some_and(Input::bwf);
            self.status = crate::i18n::message(
                "Проверяю WAV дубля   ·   {}",
                &[format_args!("{}", path.display())],
            );
            self.importing = Some(job(move || {
                let result = stream.finish_take().and_then(|(raw, trim)| {
                    eprintln!("Вход {raw}   ·   пропуск {trim}   ·   начало {at}");
                    if bwf {
                        return take::bwf::export(&path, at, s.rate, raw, trim).map(Imported::Wav);
                    }
                    take::append_aligned(s, at, &path, &output, &take::host()?, trim)
                        .map(Box::new)
                        .map(Imported::Session)
                });
                result.map_err(|e| {
                    crate::i18n::message(
                        "{e}   ·   файл входа {}",
                        &[format_args!("{e}"), format_args!("{}", path.display())],
                    )
                    .into()
                })
            }));
            return;
        }
        match &self.input {
            Some(Input::File(path)) => {
                let path = path.clone();
                self.status = crate::tr("Добавляю WAV на новую дорожку в рабочей копии…").into();
                self.importing = Some(job(move || {
                    take::append(s, at, &path, &output, &take::host()?)
                        .map(Box::new)
                        .map(Imported::Session)
                }))
            }
            Some(Input::Mic { guide: None, .. }) => self.open_input(at, None),
            Some(Input::Mic {
                guide: Some(correction),
                ..
            }) => {
                let (audio, solo) = (self.audio.clone(), self.solo);
                let correction = *correction;
                self.recording = Some(Recording::Preparing {
                    at,
                    mix: job(move || {
                        let pcm = audio.mix(&s, solo)?;
                        let at = usize::try_from(at)?;
                        let data = pcm
                            .get(at..)
                            .ok_or(crate::tr("После курсора нет фонограммы"))?;
                        let peaks = data[..data.len().min(180 * s.rate as usize)]
                            .chunks(peak_step(s.rate))
                            .map(|block| block.iter().fold(0f32, |peak, x| peak.max(x.abs())))
                            .collect();
                        Ok((
                            Guide {
                                pcm,
                                at,
                                correction,
                            },
                            peaks,
                        ))
                    }),
                });
            }
            None => (),
        }
    }

    pub(super) fn take_tick(&mut self, w: &mut Window) {
        match &mut self.recording {
            Some(Recording::Preparing { mix, at }) => {
                let at = *at;
                let result = match mix.try_recv() {
                    Ok(v) => v,
                    Err(TryRecvError::Disconnected) => {
                        Err(crate::tr("Подготовка фонограммы прервана").into())
                    }
                    Err(TryRecvError::Empty) => {
                        w.request_animation_frame();
                        return;
                    }
                };
                self.recording = None;
                match result {
                    Ok(prepared) => self.open_input(at, Some(prepared)),
                    Err(e) => {
                        self.status = crate::i18n::message(
                            "Фонограмма не готова   ·   {e}",
                            &[format_args!("{e}")],
                        )
                    }
                }
            }
            Some(Recording::Active { stream, at, .. }) => {
                self.t
                    .position
                    .store(*at + stream.take_frames() as u64, Release);
                if stream.ended() {
                    self.take_action()
                }
            }
            None => (),
        }
        if let Some(result) = finished(&mut self.importing) {
            match result {
                Err(e) => {
                    self.status =
                        crate::i18n::message("Дубль не добавлен   ·   {e}", &[format_args!("{e}")]);
                    eprintln!("{}", self.status);
                }
                Ok(Imported::Wav(path)) => {
                    self.status = crate::i18n::message(
                        "WAV с меткой времени   ·   {}",
                        &[format_args!("{}", path.display())],
                    );
                    eprintln!("{}", self.status);
                    self.last_copy = Some(path);
                }
                Ok(Imported::Session(added)) => {
                    // Preserve a soloed guide across retries by stable route ID.
                    // Otherwise the just-recorded take leaks into the next cue mix.
                    self.solo = self.solo.and_then(|i| {
                        let id = &self.session.tracks[i].id;
                        added.session.tracks.iter().position(|t| &t.id == id)
                    });
                    self.audio = added.audio;
                    self.session = added.session;
                    self.fit();
                    self.select(added.index);
                    let path = self.session.file.clone();
                    self.status = crate::i18n::message(
                        "Открыта копия с новым дублем   ·   {}",
                        &[format_args!("{}", path.display())],
                    );
                    eprintln!("{}", self.status);
                    self.last_copy = Some(path);
                }
            }
        }
        if self.recording.is_some() || self.importing.is_some() {
            w.request_animation_frame()
        }
    }
}
