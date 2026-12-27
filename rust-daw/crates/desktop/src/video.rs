//! FilmCraft decoders run off the GPUI and CPAL threads. An editable
//! session has one producer. Live copies have an independent read-only ruler.
mod strip;
use daw_lab_audio::{Pcm, media};
use gpui::{RenderImage, Window};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, mpsc};
use strip::{Strip, Tile};
pub(crate) struct Pipe {
    child: Child,
    tx: ChildStdin,
    rx: BufReader<ChildStdout>,
}
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Pipe {
    pub(crate) fn open(path: &Path) -> media::Result<Self> {
        let exe = std::env::current_exe()?
            .with_file_name(format!("daw-video{}", std::env::consts::EXE_SUFFIX));
        let mut child = Command::new(exe)
            .arg(path.canonicalize()?)
            .arg("--pipe")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self {
            tx: child.stdin.take().unwrap(),
            rx: BufReader::new(child.stdout.take().unwrap()),
            child,
        })
    }
    pub(crate) fn call(&mut self, p: &Value) -> media::Result<(Value, Vec<u8>)> {
        writeln!(self.tx, "{p}")?;
        self.tx.flush()?;
        let mut line = String::new();
        if self.rx.read_line(&mut line)? == 0 {
            return Err("Остановился процесс видео".into());
        }
        let mut header: Value = serde_json::from_str(&line)?;
        if header["ok"] != true {
            return Err(header["error"]
                .as_str()
                .unwrap_or("Ошибка FilmCraft")
                .to_string()
                .into());
        }
        let size = header["bytes"]
            .as_u64()
            .filter(|n| *n <= 1920 * 1080 * 4)
            .ok_or("Размер кадра")? as usize;
        let mut bytes = vec![0; size];
        self.rx.read_exact(&mut bytes)?;
        Ok((header["result"].take(), bytes))
    }
}
type AudioMix = Option<(Pcm, u32, i16)>;
type Reply = Result<(Value, Vec<u8>, String), String>;
pub struct Video {
    pub info: Value,
    pub img: Option<Arc<RenderImage>>,
    pub busy: bool,
    strip: Strip,
    pub(crate) cuts: Vec<i64>,
    reader: Option<Reader>,
    slot: Option<Tile>,
    last: Option<(u64, bool)>,
    // Exact program tick requested by the local review panel. Keep separate
    // from the asynchronous timeline strip and ordinary playback requests.
    precise: Option<(u64, u64)>,
    displayed_tick: Option<u64>,
    failed: bool,
    tx: mpsc::Sender<(Value, AudioMix)>,
    rx: mpsc::Receiver<Reply>,
}
impl Video {
    pub fn open(path: &Path, audio: bool) -> media::Result<(Self, Option<(u32, Pcm)>)> {
        let mut pipe = Pipe::open(path)?;
        let info = pipe.call(&json!({"op":"info"}))?.0;
        let seconds = info["seconds"]
            .as_f64()
            .filter(|n| *n > 0.)
            .ok_or("Пустая секвенция")?;
        let sound = if audio {
            let tmp = tempfile::tempdir()?;
            let wav = tmp.path().join("preview.wav");
            if seconds <= 180. && info["audio_clips"].as_u64().unwrap_or(0) > 0 {
                pipe.call(&json!({"op":"wav","path":wav}))?;
                Some(media::read(&wav)?)
            } else {
                Some((
                    48000,
                    vec![0.; (seconds.min(180.) * 48000.).ceil() as usize].into(),
                ))
            }
        } else {
            None
        };
        let (tx, jobs) = mpsc::channel::<(Value, AudioMix)>();
        let (results, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (mut job, mix) in jobs {
                let reply = (|| -> media::Result<_> {
                    let tmp;
                    if let Some((pcm, rate, db)) = mix {
                        tmp = tempfile::tempdir()?;
                        let path = tmp.path().join("mix.wav");
                        let clips = media::write(&path, &pcm, rate, db)?;
                        if clips > 0 {
                            return Err(
                                format!("Перегрузка в миксе ({clips}). Убавь мастер").into()
                            );
                        }
                        job["wav"] = json!(path);
                    }
                    let (mut value, bytes) = pipe.call(&job)?;
                    let mut msg = String::new();
                    if bytes.is_empty() {
                        value = pipe.call(&json!({"op":"info"}))?.0;
                        msg = job["path"]
                            .as_str()
                            .map(|f| format!("Записано · {f}"))
                            .unwrap_or_else(|| "Монтаж FilmCraft обновлён".into());
                    }
                    Ok((value, bytes, msg))
                })()
                .map_err(|e| e.to_string());
                if results.send(reply).is_err() {
                    break;
                }
            }
        });
        Ok((
            Self {
                info,
                img: None,
                busy: false,
                strip: Strip::default(),
                cuts: Vec::new(),
                reader: None,
                slot: None,
                last: None,
                precise: None,
                displayed_tick: None,
                failed: false,
                tx,
                rx,
            },
            sound,
        ))
    }
    pub fn edit(&mut self, p: Value, mix: AudioMix) -> String {
        if self.failed {
            return "Видеопроцесс завершён".into();
        }
        if self.busy {
            return "Идёт обработка кадра. Повтори команду после паузы".into();
        }
        if matches!(p["op"].as_str(), Some("split" | "trim" | "undo" | "redo")) {
            self.strip.reset();
        }
        self.busy = self.tx.send((p, mix)).is_ok();
        self.last = None;
        "Видеомонтаж…".into()
    }
    pub fn live(path: &Path) -> media::Result<Self> {
        let (mut video, _) = Self::open(path, false)?;
        video.reader = Some(Reader::new(path));
        Ok(video)
    }
    pub fn retired(self) -> impl Iterator<Item = Arc<RenderImage>> {
        self.img.into_iter().chain(self.strip.images())
    }
    pub fn thumbnails(&self) -> impl Iterator<Item = (i64, i64, Option<&Arc<RenderImage>>)> {
        self.strip.frames()
    }
    pub(crate) fn request_still(&mut self, sample: u64, ticks: u64) {
        self.precise = Some((sample, ticks));
    }
    pub(crate) fn still(&self, ticks: u64) -> Option<&Arc<RenderImage>> {
        (self.displayed_tick == Some(ticks)).then_some(self.img.as_ref()?)
    }
    pub fn thumbnail_count(&self) -> usize {
        self.strip.count()
    }
    pub fn poll(
        &mut self,
        w: &mut Window,
        pos: u64,
        rate: u32,
        visible: bool,
        ruler: Option<(f64, f64)>,
        message: &mut String,
    ) {
        if self.failed {
            return;
        }
        if self.busy {
            match self.rx.try_recv() {
                Ok(result) => {
                    self.busy = false;
                    let slot = self.slot.take();
                    match result {
                        Ok((value, bytes, msg)) if bytes.is_empty() => {
                            self.info = value;
                            *message = msg;
                        }
                        Ok((value, bytes, _)) => {
                            let frame = decode(&value, bytes);
                            if let Some(tile) = slot {
                                self.strip.accept(tile, frame);
                            } else if let Some(frame) = frame {
                                self.displayed_tick = value["ticks"].as_u64();
                                if let Some(old) = self.img.replace(frame) {
                                    let _ = w.drop_image(old);
                                }
                            }
                        }
                        Err(e) => {
                            if let Some(tile) = slot {
                                self.strip.accept(tile, None);
                            }
                            *message = e;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.failed = true;
                    self.busy = false;
                    *message = "Завершился процесс видео".into();
                    return;
                }
                _ => (),
            }
        }
        let precise = self.precise.take();
        if (visible || precise.is_some()) && !self.busy {
            // Frame edges are stored at the nearest sample, not the next sample.
            let index = ((pos as f64 + 0.5) * self.info["fps"].as_f64().unwrap_or(25.)
                / rate as f64) as u64;
            let (pos, key) = precise.map_or((pos, (index, false)), |(sample, ticks)| {
                (sample, (ticks, true))
            });
            if self.last != Some(key) {
                self.last = Some(key);
                self.busy = self
                    .tx
                    .send((
                        json!({"op":"frame","width":800,"frame":pos,"rate":rate}),
                        None,
                    ))
                    .is_ok()
            }
        }
        if let Some(reader) = &mut self.reader {
            match reader.rx.try_recv() {
                Ok((tile, image)) => {
                    reader.pending = false;
                    match image {
                        Ok(frame) => self.strip.accept(tile, Some(frame)),
                        Err(e) => {
                            self.strip.accept(tile, None);
                            *message = e;
                        }
                    }
                }
                // On an unavailable secondary decoder use the monitor's
                // ordered queue. Editable FilmCraft sessions always use it.
                Err(mpsc::TryRecvError::Disconnected) => self.reader = None,
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        self.strip.release(w);
        if let Some((origin, length)) = ruler {
            let duration =
                (self.info["seconds"].as_f64().unwrap_or_default() * rate as f64).round() as i64;
            let single = [duration];
            let cuts = if self.cuts.is_empty() {
                &single[..]
            } else {
                &self.cuts
            };
            if let Some(tile) = self.strip.plan(cuts, origin as i64, length as i64) {
                if let Some(reader) = &mut self.reader {
                    if !reader.pending {
                        reader.pending = reader.tx.send((tile, rate)).is_ok();
                        if !reader.pending {
                            self.reader = None;
                            w.request_animation_frame();
                        }
                    }
                } else if !self.busy {
                    self.busy = self.tx.send((thumbnail(tile, rate), None)).is_ok();
                    if self.busy {
                        self.slot = Some(tile);
                    }
                }
            }
        }
        if self.busy || self.reader.as_ref().is_some_and(|r| r.pending) {
            w.request_animation_frame()
        }
    }
}

fn decode(value: &Value, bytes: Vec<u8>) -> Option<Arc<RenderImage>> {
    let bitmap = image::RgbaImage::from_raw(
        u32::try_from(value["width"].as_u64()?).ok()?,
        u32::try_from(value["height"].as_u64()?).ok()?,
        bytes,
    )?;
    Some(Arc::new(RenderImage::new([image::Frame::new(bitmap)])))
}

fn thumbnail(tile: Tile, rate: u32) -> Value {
    json!({"op":"frame","width":192,"frame":tile.at(),"rate":rate})
}

type TileReply = (Tile, Result<Arc<RenderImage>, String>);
struct Reader {
    tx: mpsc::Sender<(Tile, u32)>,
    rx: mpsc::Receiver<TileReply>,
    pending: bool,
}
impl Reader {
    fn new(path: &Path) -> Self {
        let path = path.to_owned();
        let (tx, jobs) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        // Open lazily. At most one outstanding tile, no queue of obsolete
        // seeks. A changed live document gets a new reader and cache.
        std::thread::spawn(move || {
            let mut pipe = None;
            for (tile, rate) in jobs {
                if pipe.is_none() {
                    pipe = Pipe::open(&path).ok();
                }
                let Some(pipe) = pipe.as_mut() else {
                    break;
                };
                let result = pipe
                    .call(&thumbnail(tile, rate))
                    .map_err(|e| e.to_string())
                    .and_then(|(v, bytes)| {
                        decode(&v, bytes).ok_or_else(|| "Не удалось прочитать миниатюру".to_owned())
                    });
                if results.send((tile, result)).is_err() {
                    break;
                }
            }
        });
        Self {
            tx,
            rx,
            pending: false,
        }
    }
}
