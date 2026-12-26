// SPDX-License-Identifier: GPL-3.0-or-later
//! One copy per window. Only the worker owns the engine or accesses files.
use daw_control::engine::{Engine, Error, Snapshot, Track, Transport, Version, copy_session};
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};

#[derive(Debug)]
pub struct Source {
    pub host: PathBuf,
    pub original: PathBuf,
    pub copies: PathBuf,
}

impl Source {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, &'static str> {
        const HELP: &str =
            "ardour_session /path/dawlab-engine /path/Project/Project.ardour /path/copies";
        let paths: Vec<_> = args.into_iter().map(PathBuf::from).collect();
        if paths.len() != 3 || !paths.iter().all(|p| p.is_absolute()) {
            return Err(HELP);
        }
        let [host, original, copies] = paths.try_into().map_err(|_| HELP)?;
        Ok(Self {
            host,
            original,
            copies,
        })
    }
}

/// Convert the *observed* coefficient, not a local fader position. One upward step
/// from silence starts at -60 dB. Never raise a quieter finite input to that floor.
pub fn step(t: &Track, db: i8) -> f64 {
    let next = match db {
        0 => 1.0,
        1.. if t.gain == 0.0 => 0.001,
        _ => t.gain * 10_f64.powf(f64::from(db) / 20.0),
    };
    next.min(t.max_gain)
}

pub fn target(s: &Snapshot, seconds: i32) -> i64 {
    let session = &s.session;
    let offset = i64::from(seconds) * i64::from(session.rate);
    session
        .transport
        .sample
        .saturating_add(offset)
        .clamp(0, session.end.max(0))
}

pub fn clock(sample: i64, rate: u32) -> String {
    if rate == 0 {
        return "—".into();
    }
    let ms = u128::from(sample.unsigned_abs()) * 1_000 / u128::from(rate);
    let sign = if sample < 0 { "−" } else { "" };
    format!(
        "{sign}{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

#[derive(Clone, Debug)]
pub enum Edit {
    Play,
    Stop,
    Seek(i64),
    Gain(String, f64),
    Undo,
    Redo,
    Save,
}

impl Edit {
    pub fn enabled(&self, snap: &Snapshot) -> bool {
        let s = &snap.session;
        let t = &s.transport;
        if matches!(self, Self::Stop) {
            return !t.stopped;
        }
        if !t.stopped || t.record_enabled || t.recording {
            return false;
        }
        match self {
            Self::Play => t.sample < s.end,
            Self::Seek(at) => (0..=s.end).contains(at),
            Self::Gain(id, value) => s.tracks.iter().any(|track| {
                track.id == *id
                    && track.writable
                    && value.is_finite()
                    && (0.0..=track.max_gain).contains(value)
                    && track.gain != *value
            }),
            Self::Undo => s.undo,
            Self::Redo => s.redo,
            Self::Save => s.dirty,
            Self::Stop => true,
        }
    }

    fn perform(self, engine: &mut Engine, v: &Version) -> Result<Snapshot, Error> {
        match self {
            Self::Play => {
                engine.play(v)?;
            }
            Self::Stop => {
                engine.stop()?;
            }
            Self::Seek(at) => {
                engine.seek(v, at)?;
            }
            Self::Gain(id, value) => return engine.set_gain(v, &id, value),
            Self::Undo => return engine.undo_gain(v),
            Self::Redo => return engine.redo_gain(v),
            Self::Save => return engine.save(v),
        }
        // A locate or stop can change automated controls.
        engine.snapshot()
    }
}

enum Request {
    Open,
    Apply(Version, Edit),
    Poll,
    Close,
}

enum Event {
    Copied(PathBuf),
    Snapshot(Snapshot, String),
    Status(Transport),
    Ended(Snapshot),
    Fault(String),
}

fn explain(e: &Error) -> String {
    let Error::Rejected { code, .. } = e else {
        return e.to_string();
    };
    let reason = match code.as_str() {
        "unsupported_processor" | "unsupported_plugin" => {
            "Сессия с плагинами пока не поддерживается"
        }
        "external_media" | "missing_media" => "Нужны все исходные файлы в папке сессии",
        "record_armed" | "unsafe_transport" => {
            "Требуется остановленная сессия без готовых к записи дорожек"
        }
        "unsupported_history" => "Не удалось восстановить историю без потерь",
        "stale" => "Снимок устарел. Проверьте обновлённые уровни",
        "changed_on_disk" => "Копия изменена другой программой",
        "save_failed" => "Сохранение не подтверждено. Проверьте файлы копии",
        _ => "Движок отклонил запрос",
    };
    format!("{reason} ({code})")
}

fn run(src: Source, rx: Receiver<Request>, tx: &mpsc::Sender<Event>) -> Result<(), Error> {
    if !matches!(rx.recv(), Ok(Request::Open)) {
        return Ok(());
    }
    if !src.host.is_file() {
        return Err(io::Error::other("Не найден исполняемый файл движка").into());
    }
    let path = copy_session(&src.original, &src.copies)?;
    // Report the persistent location even if the native host refuses this project.
    eprintln!("DAW Lab · {}", path.display());
    if tx.send(Event::Copied(path.clone())).is_err() {
        return Ok(());
    }
    let mut engine = Engine::open(&src.host, &path)?;
    let hello = format!("{} · {}", engine.hello().backend, engine.hello().build);
    if tx.send(Event::Snapshot(engine.snapshot()?, hello)).is_err() {
        return engine.close();
    }
    while let Ok(request) = rx.recv() {
        let event = match request {
            Request::Open | Request::Close => break,
            Request::Poll => {
                let t = engine.transport()?;
                if t.stopped {
                    Event::Ended(engine.snapshot()?)
                } else {
                    Event::Status(t)
                }
            }
            Request::Apply(v, edit) => {
                let saving = matches!(edit, Edit::Save);
                match edit.perform(&mut engine, &v) {
                    Ok(s) => {
                        let text = if saving && !s.session.dirty {
                            "Копия сохранена"
                        } else {
                            ""
                        };
                        Event::Snapshot(s, text.into())
                    }
                    Err(e @ Error::Rejected { .. }) => {
                        // Refresh only. Never replay a mutation or a save on the new revision.
                        Event::Snapshot(engine.snapshot()?, explain(&e))
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        if tx.send(event).is_err() {
            break;
        }
    }
    engine.close()
}

/// Keep this handle outside the GUI event loop. Closing may have to wait for the child.
pub struct Driver(SyncSender<Request>, JoinHandle<()>);
impl Driver {
    pub fn finish(self) {
        let _ = self.0.send(Request::Close);
        if self.1.join().is_err() {
            eprintln!("DAW Lab · ошибка завершения рабочего потока");
        }
    }
}

pub struct Client {
    tx: SyncSender<Request>,
    rx: Receiver<Event>,
    pub snapshot: Option<Snapshot>,
    pub path: Option<PathBuf>,
    pub message: String,
    pub busy: bool,
    pub failed: bool,
    polling: bool,
}

impl Client {
    pub fn new(source: Source) -> io::Result<(Self, Driver)> {
        // One status request and one foreground action, processed in order.
        let (tx, requests) = mpsc::sync_channel(2);
        let (events, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("lab-session".into())
            .spawn(move || {
                if let Err(e) = run(source, requests, &events) {
                    let reason = explain(&e);
                    eprintln!("DAW Lab · {reason}");
                    let _ = events.send(Event::Fault(reason));
                }
            })?;
        let driver = Driver(tx.clone(), worker);
        Ok((
            Self {
                tx,
                rx,
                snapshot: None,
                path: None,
                message: String::new(),
                busy: false,
                failed: false,
                polling: false,
            },
            driver,
        ))
    }

    pub fn open(&mut self) {
        if self.snapshot.is_none() && self.path.is_none() && !self.busy && !self.failed {
            self.send(Request::Open);
            if self.busy {
                self.message = "Копирую сессию и медиа…".into();
            }
        }
    }

    pub fn submit(&mut self, version: &Version, action: Edit) {
        if !self.failed
            && !self.busy
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| &s.version == version && action.enabled(s))
        {
            self.send(Request::Apply(version.clone(), action));
        }
    }

    fn send(&mut self, req: Request) {
        let poll = matches!(req, Request::Poll);
        if self.tx.try_send(req).is_err() {
            self.fail("Нет связи с движком".into());
        } else if poll {
            self.polling = true;
        } else {
            self.busy = true;
            self.message.clear();
        }
    }

    fn fail(&mut self, reason: String) {
        self.message = format!("Операция не подтверждена. {reason}");
        self.failed = true;
        self.busy = false;
        self.polling = false;
    }

    pub fn active(&self) -> bool {
        !self.failed
            && (self.busy
                || self.polling
                || self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| !s.session.transport.stopped))
    }

    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        while !self.failed {
            match self.rx.try_recv() {
                Ok(Event::Copied(path)) => {
                    self.path = Some(path);
                    self.message = "Открываю копию…".into();
                }
                Ok(Event::Snapshot(s, message)) => {
                    self.snapshot = Some(s);
                    self.message = message;
                    self.busy = false;
                }
                Ok(Event::Status(t)) => {
                    if let Some(s) = &mut self.snapshot {
                        s.session.transport = t;
                    }
                    self.polling = false;
                }
                Ok(Event::Ended(s)) => {
                    self.snapshot = Some(s);
                    self.polling = false;
                }
                Ok(Event::Fault(reason)) => self.fail(reason),
                Err(TryRecvError::Disconnected) => self.fail("Движок отключён".into()),
                Err(TryRecvError::Empty) => break,
            }
            changed = true;
        }
        if self.active() && !self.busy && !self.polling {
            self.send(Request::Poll);
        }
        changed || self.failed
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
