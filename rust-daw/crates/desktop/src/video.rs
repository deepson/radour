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
    strip_edit: bool,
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
                strip_edit: false,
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
        let changes_strip = matches!(p["op"].as_str(), Some("split" | "trim" | "undo" | "redo"));
        self.busy = self.tx.send((p, mix)).is_ok();
        self.strip_edit = self.busy && changes_strip;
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
        let mut strip_error = None;
        let mut status = None;
        if self.busy {
            match self.rx.try_recv() {
                Ok(result) => {
                    self.busy = false;
                    let slot = self.slot.take();
                    let edited = std::mem::take(&mut self.strip_edit);
                    match result {
                        Ok((value, bytes, msg)) if bytes.is_empty() && slot.is_none() => {
                            // Keep the last confirmed images on a rejected edit.
                            // The old read-only producer cannot serve a new revision.
                            if edited {
                                self.strip.reset();
                                self.cuts.clear();
                                self.reader = None;
                            }
                            self.info = value;
                            status = Some(msg);
                        }
                        Ok((value, bytes, _)) => {
                            let frame = decode(&value, bytes);
                            if let Some(tile) = slot {
                                if frame.is_none() {
                                    strip_error =
                                        Some((tile, "Не удалось прочитать миниатюру".to_owned()));
                                }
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
                                strip_error = Some((tile, e));
                            } else {
                                status = Some(e);
                            }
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
                            strip_error = Some((tile, e));
                        }
                    }
                }
                // On an unavailable secondary decoder use the monitor's
                // ordered queue. Editable FilmCraft sessions always use it.
                Err(mpsc::TryRecvError::Disconnected) => self.reader = None,
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        self.strip
            .configure(rate, &self.cuts, || thumbnail_cuts(&self.info, rate));
        if let Some((origin, length)) = ruler
            && let Some(tile) = self.strip.next(origin as i64, length as i64)
        {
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
        self.strip.release(w);
        if let Some(msg) = status {
            *message = msg;
        } else if let Some((tile, error)) = strip_error
            && ruler.is_some()
            && self.strip.failed_visible(tile)
        {
            *message = error;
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

// Standalone projects can contain gaps and overlapping video tracks.
// Stop a preview at every edge, including the end of a trimmed clip.
fn thumbnail_cuts(info: &Value, rate: u32) -> Vec<i64> {
    let sample = |seconds: f64| (seconds * f64::from(rate)).round() as i64;
    let end = sample(info["seconds"].as_f64().unwrap_or_default());
    let mut cuts = vec![end];
    if let Some(clips) = info["video"].as_array() {
        for clip in clips {
            let Some(start) = clip["start"].as_f64() else {
                continue;
            };
            let Some(duration) = clip["duration"].as_f64() else {
                continue;
            };
            for at in [sample(start), sample(start + duration)] {
                if at > 0 && at < end {
                    cuts.push(at);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
    }
    cuts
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_previews_stop_at_overlaps_and_gaps_in_track_order() {
        let info = json!({"seconds": 2.0, "video": [
            {"start": 0.9, "duration": 1.1},
            {"start": 0.0, "duration": 0.117},
            {"start": 0.117, "duration": 0.253},
            {"start": 0.25, "duration": 0.15}
        ]});
        let cuts = thumbnail_cuts(&info, 1000);
        assert_eq!(cuts, [117, 250, 370, 400, 900, 2000]);
        let mut strip = Strip::default();
        strip.configure(1000, &[], || cuts.clone());
        strip.next(0, 800);
        for (a, b, _) in strip.frames() {
            assert!(!cuts.iter().any(|&cut| a < cut && cut < b));
        }
    }

    #[test]
    fn standalone_edges_round_absolute_times_and_fall_back_to_the_duration() {
        let info = json!({"seconds": 2, "video":[{"start":0.1004, "duration":0.1004}]});
        assert_eq!(thumbnail_cuts(&info, 1000), [100, 201, 2000]);
        assert_eq!(thumbnail_cuts(&json!({"seconds":2}), 44100), [88200]);
    }
}
