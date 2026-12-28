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
            return Err(crate::tr("Остановился процесс видео").into());
        }
        let mut header: Value = serde_json::from_str(&line)?;
        if header["ok"] != true {
            return Err(header["error"]
                .as_str()
                .unwrap_or(crate::tr("Ошибка FilmCraft"))
                .to_string()
                .into());
        }
        let size = header["bytes"]
            .as_u64()
            .filter(|n| *n <= 1920 * 1080 * 4)
            .ok_or(crate::tr("Размер кадра"))? as usize;
        let mut bytes = vec![0; size];
        self.rx.read_exact(&mut bytes)?;
        Ok((header["result"].take(), bytes))
    }
}
type AudioMix = Option<(Pcm, u32, i16)>;
type Reply = Result<(Value, Vec<u8>, String), String>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct FrameRequest {
    sample: u64,
    rate: u32,
    tick: Option<u64>,
}

impl FrameRequest {
    fn moving_preview(self, target: Self) -> bool {
        self.rate == target.rate && self.tick.is_none() && target.tick.is_none()
    }

    fn can_show(self, wanted: Option<Self>, settled: bool) -> bool {
        wanted.is_some_and(|target| self == target || (!settled && self.moving_preview(target)))
    }

    fn coalesce(self, target: Self, fps: f64, settled: bool) -> bool {
        // Nominal FPS limits work during motion only. A VFR source can
        // change picture between two samples in the same nominal frame.
        let index = |sample: u64| ((sample as f64 + 0.5) * fps / f64::from(self.rate)) as u64;
        !settled && self.moving_preview(target) && index(self.sample) == index(target.sample)
    }
}

pub struct Video {
    pub info: Value,
    pub img: Option<Arc<RenderImage>>,
    pub busy: bool,
    strip: Strip,
    // Some for a submitted editor command, including saves. Its reply
    // remains distinct from an invalidated monitor job with no target.
    edit_changes_strip: Option<bool>,
    pub(crate) cuts: Vec<i64>,
    reader: Option<Reader>,
    slot: Option<Tile>,
    last: Option<FrameRequest>,
    wanted: Option<FrameRequest>,
    retried: bool,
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
            .ok_or(crate::tr("Пустая секвенция"))?;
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
                            return Err(crate::i18n::message(
                                "Перегрузка в миксе ({clips}). Убавь мастер",
                                &[format_args!("{clips}")],
                            )
                            .into());
                        }
                        job["wav"] = json!(path);
                    }
                    let (mut value, bytes) = pipe.call(&job)?;
                    let mut msg = String::new();
                    if bytes.is_empty() {
                        value = pipe.call(&json!({"op":"info"}))?.0;
                        msg = job["path"]
                            .as_str()
                            .map(|f| crate::i18n::message("Записано · {f}", &[format_args!("{f}")]))
                            .unwrap_or_else(|| crate::tr("Монтаж FilmCraft обновлён").into());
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
                edit_changes_strip: None,
                cuts: Vec::new(),
                reader: None,
                slot: None,
                last: None,
                wanted: None,
                retried: false,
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
            return crate::tr("Видеопроцесс завершён").into();
        }
        if self.busy {
            return crate::tr("Идёт обработка кадра. Повтори команду после паузы").into();
        }
        let changes_strip = matches!(p["op"].as_str(), Some("split" | "trim" | "undo" | "redo"));
        self.busy = self.tx.send((p, mix)).is_ok();
        self.edit_changes_strip = self.busy.then_some(changes_strip);
        self.last = None;
        self.retried = false;
        crate::tr("Видеомонтаж…").into()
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
    fn clear_picture(&mut self, w: &mut Window) {
        self.displayed_tick = None;
        if let Some(old) = self.img.take() {
            let _ = w.drop_image(old);
        }
    }

    fn monitor_reply(&mut self, w: &mut Window, reply: Reply, settled: bool) -> Option<String> {
        let sent = self.last?;
        let current = self.wanted == self.last;
        // Playback can use a lagging frame, but once the cursor is still
        // only its own reply should replace the monitor texture.
        if !sent.can_show(self.wanted, settled) || (!current && reply.is_err()) {
            self.last = None;
            return None;
        }
        let error = match reply {
            Ok((value, bytes, _)) => {
                let tick = value["ticks"].as_u64();
                if sent.tick.is_none_or(|t| tick == Some(t))
                    && let Some(image) = decode(&value, bytes)
                {
                    self.clear_picture(w);
                    self.img = Some(image);
                    self.displayed_tick = tick;
                    self.retried = false;
                    return None;
                }
                crate::tr("Не удалось получить запрошенный кадр").to_owned()
            }
            Err(error) => error,
        };
        if current && self.retried {
            self.clear_picture(w);
            return Some(error);
        }
        self.last = None;
        self.retried = current;
        None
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
        let wanted = match self.precise.take() {
            Some((sample, tick)) => Some(FrameRequest {
                sample,
                rate,
                tick: Some(tick),
            }),
            None => visible.then_some(FrameRequest {
                sample: pos,
                rate,
                tick: None,
            }),
        };
        let settled = self.wanted == wanted;
        if !settled {
            self.wanted = wanted;
            if self.retried && !self.busy {
                self.last = None;
            }
            self.retried = false;
        }
        let mut strip_error = None;
        let mut status = None;
        if self.busy {
            match self.rx.try_recv() {
                Ok(result) => {
                    self.busy = false;
                    let slot = self.slot.take();
                    let edited = self.edit_changes_strip.take();
                    match result {
                        reply if slot.is_none() && edited.is_none() => {
                            status = self.monitor_reply(w, reply, settled);
                        }
                        Ok((value, bytes, msg)) if bytes.is_empty() && slot.is_none() => {
                            // Keep the last confirmed images on a rejected edit.
                            // The old read-only producer cannot serve a new revision.
                            if edited == Some(true) {
                                self.strip.reset();
                                self.cuts.clear();
                                self.reader = None;
                            }
                            self.info = value;
                            status = Some(msg);
                        }
                        Ok((value, bytes, _)) => {
                            if let Some(tile) = slot {
                                let frame = decode(&value, bytes);
                                if frame.is_none() {
                                    strip_error = Some((
                                        tile,
                                        crate::tr("Не удалось прочитать миниатюру").to_owned(),
                                    ));
                                }
                                self.strip.accept(tile, frame);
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
                    self.clear_picture(w);
                    *message = crate::tr("Завершился процесс видео").into();
                    return;
                }
                _ => (),
            }
        }
        if self
            .strip
            .configure(rate, &self.cuts, || thumbnail_cuts(&self.info, rate))
        {
            self.last = None;
            self.retried = false;
            self.clear_picture(w);
        }
        let mut settling = false;
        if !self.busy
            && let Some(target) = wanted
            && self.last != wanted
        {
            let fps = self.info["fps"].as_f64().unwrap_or(25.);
            if self
                .last
                .is_some_and(|last| last.coalesce(target, fps, settled))
            {
                // One more paint is necessary even if this was the last
                // mouse event. Keep the primary decoder free for it.
                settling = true;
            } else {
                self.last = wanted;
                self.busy = self
                    .tx
                    .send((
                        json!({"op":"frame","width":800,"frame":target.sample,"rate":rate}),
                        None,
                    ))
                    .is_ok();
                if !self.busy {
                    self.failed = true;
                    self.clear_picture(w);
                    *message = crate::tr("Завершился процесс видео").into();
                    return;
                }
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
            } else if !self.busy && !settling {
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
        if settling || self.busy || self.reader.as_ref().is_some_and(|r| r.pending) {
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
                        decode(&v, bytes)
                            .ok_or_else(|| crate::tr("Не удалось прочитать миниатюру").to_owned())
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
    fn monitor_keeps_moving_but_honours_the_exact_mouse_release() {
        let first = FrameRequest {
            sample: 1,
            rate: 48000,
            tick: None,
        };
        let last = FrameRequest {
            sample: 1517,
            ..first
        };
        assert!(first.coalesce(last, 25., false));
        assert!(first.can_show(Some(last), false));
        assert!(!first.coalesce(last, 25., true));
        assert!(!first.can_show(Some(last), true));
        assert!(last.can_show(Some(last), true));
        assert!(!last.can_show(None, false));
    }

    #[test]
    fn monitor_never_borrows_a_preview_across_a_still_or_sample_rate_change() {
        let first = FrameRequest {
            sample: 100,
            rate: 48000,
            tick: None,
        };
        for other in [
            FrameRequest {
                rate: 44100,
                ..first
            },
            FrameRequest {
                tick: Some(0),
                ..first
            },
        ] {
            assert!(!first.coalesce(other, 25., false));
            assert!(!first.can_show(Some(other), false));
            assert!(!other.can_show(Some(first), false));
        }
    }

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
