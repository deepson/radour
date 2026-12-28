// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Audio, Session, model::Change};
use crate::ui::control::{self, Request};
use daw_lab_audio::{
    Pcm,
    device::{Device, Transport},
    media::Result as DawResult,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::Ordering::{Acquire, Release},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Instant,
};

pub(super) mod paint;
mod record;
use super::take::{Imported, Input};
use record::Recording;

pub(super) fn run(
    session: Session,
    audio: Arc<Audio>,
    output: PathBuf,
    backend: String,
    control: Option<Option<String>>,
    input: Option<Input>,
) -> DawResult<()> {
    let t = Arc::new(Transport::default());
    let capture_backend = backend.clone();
    let (device, backend) = if backend == "silent" {
        (None, crate::tr("Без звука").to_string())
    } else {
        match Device::open(&backend, session.rate, Arc::from([]), t.clone()) {
            Ok(d) => (Some(d), backend),
            Err(e) => {
                eprintln!("Нет аудиовыхода · {e}");
                (None, crate::tr("Нет аудиовыхода").into())
            }
        }
    };
    let show_hidden = session.tracks.iter().all(|t| t.hidden);
    let selected = session
        .tracks
        .iter()
        .filter(|t| !t.hidden && !t.muted)
        .flat_map(|t| t.regions.clone())
        .min_by_key(|&i| session.start(&session.regions[i]))
        .or_else(|| {
            session
                .tracks
                .iter()
                .filter(|t| show_hidden || !t.hidden)
                .find_map(|t| t.regions.clone().next())
        })
        .unwrap_or(0);
    t.seek(session.start(&session.regions[selected]));
    let status = if session.recovery {
        crate::tr("Есть файл восстановления. Открыта сохранённая версия .ardour").to_owned()
    } else if let Some(ref action) = input {
        match action {
            Input::File(file)=>crate::i18n::message("Дубль из {}   ·   Выберите позицию и нажмите «+ Дубль из WAV». Откроется новая копия", &[format_args!("{}",file.display())]),
            Input::Mic{bwf:true,..}=>crate::tr("Отдельный WAV с позицией курсора   ·   Используйте наушники   ·   Стоп пробелом").into(),
            Input::Mic{guide:Some(correction),..}=>crate::i18n::message("Запись под фонограмму   ·   Используйте наушники   ·   Поправка {correction:+} отсч.   ·   Стоп пробелом", &[format_args!("{correction:+}")]),
            Input::Mic{..}=>crate::tr("Вход включится по кнопке записи. Остановка пробелом. Дубль и проект сохраняются отдельно").into()
        }
    } else {
        crate::tr("Исходный проект открыт только для чтения").into()
    };
    let name = session.name.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1260.), px(776.)), cx);
        cx.open_window(
            WindowOptions {
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(990.), px(490.))),
                ..Default::default()
            },
            move |w, cx| {
                w.set_window_title(&crate::i18n::message(
                    "{name} · Radour · Монтаж",
                    &[format_args!("{name}")],
                ));
                cx.new(|cx: &mut Context<Editor>| {
                    let focus = cx.focus_handle();
                    focus.focus(w, cx);
                    let weak = cx.weak_entity();
                    w.on_window_should_close(cx, move |_, cx| {
                        weak.update(cx, |v, cx| {
                            cx.notify();
                            v.can_close()
                        })
                        .unwrap_or(true)
                    });
                    let mut editor = Editor {
                        session,
                        audio,
                        device,
                        capture_backend,
                        backend,
                        t,
                        output,
                        status,
                        focus,
                        selected,
                        show_hidden,
                        solo: None,
                        origin: 0,
                        span: 1,
                        confirm: false,
                        last_copy: None,
                        saving: None,
                        input,
                        recording: None,
                        importing: None,
                        preparing: None,
                        sim: None,
                        control: control
                            .map(|m| control::start_with(daw_control::Surface::Ardour, m)),
                    };
                    editor.fit();
                    editor
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true)
    });
    Ok(())
}
struct Editor {
    session: Session,
    audio: Arc<Audio>,
    device: Option<Device>,
    capture_backend: String,
    backend: String,
    t: Arc<Transport>,
    output: PathBuf,
    status: String,
    focus: FocusHandle,
    selected: usize,
    show_hidden: bool,
    solo: Option<usize>,
    origin: u64,
    span: u64,
    confirm: bool,
    last_copy: Option<PathBuf>,
    saving: Option<Receiver<DawResult<PathBuf>>>,
    input: Option<Input>,
    recording: Option<Recording>,
    importing: Option<Receiver<DawResult<Imported>>>,
    preparing: Option<Receiver<DawResult<Pcm>>>,
    sim: Option<(Instant, u64, u64)>,
    control: Option<Receiver<Request>>,
}
fn job<T: Send + 'static>(
    f: impl FnOnce() -> DawResult<T> + Send + 'static,
) -> Receiver<DawResult<T>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}
fn finished<T>(job: &mut Option<Receiver<DawResult<T>>>) -> Option<DawResult<T>> {
    let value = match job.as_ref()?.try_recv() {
        Ok(value) => value,
        Err(TryRecvError::Disconnected) => Err(crate::tr("Фоновая операция прервана").into()),
        Err(TryRecvError::Empty) => return None,
    };
    *job = None;
    Some(value)
}

impl Editor {
    fn pos(&self) -> u64 {
        self.t.position.load(Acquire)
    }
    fn playing(&self) -> bool {
        self.t.playing.load(Acquire) || self.preparing.is_some()
    }
    fn end(&self, all: bool) -> u64 {
        self.session
            .tracks
            .iter()
            .filter(|t| all || self.show_hidden || !t.hidden)
            .flat_map(|t| t.regions.clone())
            .map(|i| {
                let r = &self.session.regions[i];
                self.session.start(r) + r.frames
            })
            .max()
            .unwrap_or(1)
            .max(1)
    }
    fn fit(&mut self) {
        self.span = self
            .end(false)
            .saturating_add(u64::from(self.session.rate) / 4);
        self.origin = 0
    }
    fn zoom(&mut self, closer: bool) {
        let max = self.end(false) + u64::from(self.session.rate) / 4;
        let old = self.span;
        self.span = if closer {
            (old / 2).max(u64::from(self.session.rate) / 10)
        } else {
            (old * 2).min(max)
        };
        self.origin = self
            .pos()
            .saturating_sub(
                (self.pos().saturating_sub(self.origin) as f64 * self.span as f64 / old as f64)
                    as u64,
            )
            .min(max.saturating_sub(self.span))
    }
    fn center(&mut self) {
        if self.pos() < self.origin || self.pos() >= self.origin + self.span {
            self.origin = self.pos().saturating_sub(self.span / 4)
        }
    }
    fn seek(&mut self, pos: u64) {
        self.t.seek(pos);
        if let Some((_, _, len)) = self.sim {
            self.sim = Some((Instant::now(), pos, len))
        }
        self.center()
    }
    fn select(&mut self, i: usize) {
        self.selected = i;
        let track = self
            .session
            .tracks
            .iter()
            .position(|t| t.regions.contains(&i))
            .unwrap();
        if self.session.tracks[track].hidden && !self.show_hidden {
            self.show_hidden = true;
            self.fit()
        }
        self.seek(self.session.start(&self.session.regions[i]));
    }
    fn navigate(&mut self, next: bool) {
        let track = self
            .session
            .tracks
            .iter()
            .find(|t| t.regions.contains(&self.selected))
            .unwrap();
        let mut order: Vec<_> = track.regions.clone().collect();
        order.sort_by_key(|&i| self.session.start(&self.session.regions[i]));
        let index = order.iter().position(|i| *i == self.selected).unwrap();
        let i = if next {
            (index + 1).min(order.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.select(order[i]);
    }
    fn stop(&mut self) {
        self.preparing = None;
        self.sim = None;
        self.t.playing.store(false, Release)
    }
    fn play(&mut self, rolling: bool) {
        if rolling == self.playing() {
            return;
        }
        if !rolling {
            self.stop();
            return;
        }
        let (s, a, solo) = (self.session.clone(), self.audio.clone(), self.solo);
        self.preparing = Some(job(move || a.mix(&s, solo)));
    }
    fn can_close(&mut self) -> bool {
        if self.recording.is_some() || self.importing.is_some() {
            return false;
        }
        if self.saving.is_some() {
            return false;
        }
        if self.session.dirty() {
            self.confirm = true;
            self.stop();
            return false;
        }
        true
    }
    fn save(&mut self) {
        if self.saving.is_some() {
            return;
        }
        self.confirm = false;
        self.status = crate::tr("Копирую медиа и проверяю новый снимок…").into();
        let (snapshot, output) = (self.session.clone(), self.output.clone());
        self.saving = Some(job(move || snapshot.save_copy(&output)));
    }
    fn change(&mut self, change: Change) -> DawResult<()> {
        if self.saving.is_some() {
            return Err(crate::tr("Дождитесь сохранения").into());
        }
        self.stop();
        self.session.edit(self.selected, change)?;
        if matches!(change, Change::Nudge(_)) {
            self.select(self.selected)
        }
        self.status = crate::tr("Правка в памяти   ·   Ctrl+S создаст отдельный проект").into();
        Ok(())
    }
    fn history(&mut self, redo: bool) -> DawResult<()> {
        if self.saving.is_some() {
            return Err(crate::tr("Дождитесь сохранения").into());
        }
        self.stop();
        let i = self
            .session
            .history(redo)
            .ok_or(crate::tr("История пуста"))?;
        self.select(i);
        self.status = if redo {
            crate::tr("Правка повторена")
        } else {
            crate::tr("Правка отменена")
        }
        .into();
        Ok(())
    }
    fn command(&mut self, id: &str, args: Value) -> DawResult<Value> {
        if (self.recording.is_some() || self.importing.is_some()) && id != "session.status" {
            return Err(crate::tr("Выполняется запись или импорт").into());
        }
        if self.confirm {
            return Err(crate::tr("Завершите диалог закрытия").into());
        }
        let signed = |key: &str| {
            args[key]
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .ok_or(crate::tr("Нужно целое число"))
        };
        match id {
            "session.status" => (),
            "session.regions" => {
                let mut list = vec![Value::Null; self.session.regions.len()];
                for t in &self.session.tracks {
                    for i in t.regions.clone() {
                        let r = &self.session.regions[i];
                        list[i] = json!({
                            "index":i, "id":r.id, "name":r.name, "track_id":t.id,
                            "track":t.name, "hidden":t.hidden, "start":self.session.start(r),
                            "length":r.frames, "gain":r.state.gain,
                            "muted":r.state.muted, "locked":r.locked
                        });
                    }
                }
                return Ok(Value::Array(list));
            }
            "region.select" => {
                let i = args["index"]
                    .as_u64()
                    .and_then(|x| usize::try_from(x).ok())
                    .filter(|&i| i < self.session.regions.len())
                    .ok_or(crate::tr("Нет региона"))?;
                self.select(i)
            }
            "transport.seek" => {
                let frame = args["frame"]
                    .as_u64()
                    .filter(|&i| i <= self.end(true))
                    .ok_or(crate::tr("За пределами сессии"))?;
                self.seek(frame)
            }
            "transport.play" => self.play(args["playing"].as_bool().ok_or("playing")?),
            "region.mute" => self.change(Change::Mute(args["muted"].as_bool().ok_or("muted")?))?,
            "region.nudge" => self.change(Change::Nudge(signed("ms")?))?,
            "region.gain" => self.change(Change::Gain(signed("delta_db")?))?,
            "edit.redo" | "edit.undo" => self.history(id == "edit.redo")?,
            _ => return Err(crate::tr("Нет такой команды").into()),
        }
        let r = &self.session.regions[self.selected];
        let preparing = matches!(self.recording, Some(Recording::Preparing { .. }));
        let guide_playing =
            matches!(&self.recording,Some(Recording::Active{stream,..}) if stream.guide_playing());
        Ok(json!({
            "name":self.session.name, "rate":self.session.rate, "frame":self.pos(),
            "selected":self.selected, "region_id":r.id, "region_start":self.session.start(r),
            "gain":r.state.gain, "muted":r.state.muted, "playing":self.t.playing.load(Acquire)||guide_playing,
            "preparing":self.preparing.is_some()||preparing, "dirty":self.session.dirty(),
            "recording":matches!(self.recording,Some(Recording::Active{..})), "guide_playing":guide_playing, "importing":self.importing.is_some(),
            "bwf_only":self.input.as_ref().is_some_and(Input::bwf), "preview":"dry_mono", "backend":self.backend
        }))
    }
    fn tick(&mut self, w: &mut Window) {
        self.take_tick(w);
        if let Some(rx) = &self.control {
            match rx.try_recv() {
                Ok((id, a, reply)) => {
                    let _ = reply.send(self.command(&id, a).map_err(|e| e.to_string()));
                }
                Err(TryRecvError::Disconnected) => self.control = None,
                Err(TryRecvError::Empty) => (),
            }
        }
        if let Some(result) = finished(&mut self.saving) {
            match result {
                Ok(path) => {
                    self.session.mark_saved();
                    self.status = crate::i18n::message(
                        "Создана копия   ·   {}",
                        &[format_args!("{}", path.display())],
                    );
                    eprintln!("{}", self.status);
                    self.last_copy = Some(path);
                }
                Err(e) => {
                    self.status =
                        crate::i18n::message("Копия не создана   ·   {e}", &[format_args!("{e}")])
                }
            }
        }
        if let Some(d) = &mut self.device {
            d.collect()
        }
        if let Some(result) = finished(&mut self.preparing) {
            match result {
                Ok(pcm) => {
                    let len = pcm.len() as u64;
                    if self.pos() >= len {
                        self.seek(0)
                    }
                    let start = self.pos();
                    self.t.seek(start);
                    if let Some(d) = &mut self.device {
                        d.publish(pcm);
                    } else {
                        self.sim = Some((Instant::now(), start, len));
                    }
                    self.t.playing.store(true, Release);
                }
                Err(e) => self.status = e.to_string(),
            }
        }
        if let Some((when, at, len)) = self.sim {
            let frame = at + (when.elapsed().as_secs_f64() * self.session.rate as f64) as u64;
            self.t.position.store(frame.min(len), Release);
            if frame >= len {
                self.stop()
            }
        }
        if self.t.errors.swap(0, Release) > 0 {
            self.stop();
            self.status = crate::tr("Сбой аудиовыхода").into()
        }
        if self.playing() {
            self.center()
        }
        if self.control.is_some() || self.saving.is_some() || self.playing() {
            w.request_animation_frame()
        }
    }
}
