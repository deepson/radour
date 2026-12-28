// SPDX-License-Identifier: GPL-3.0-or-later
//! One owner for a working copy, JACK graph and disk writer. No PCM crosses
//! the control pipe. Only the local button can send Action::Record.
use super::{Session, take};
use crate::ui::control::{self, Request};
use daw_control::engine::{self, AudioRegion, Engine, LivePorts, Snapshot, copy_session};
use daw_lab_audio::media::Result as DawResult;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    time::Duration,
};
mod clips;
mod cues;
mod film;
mod fx_wave;
mod notes;
pub(crate) use cues::CueOptions;
pub(crate) use film::FilmOptions;
mod export;
mod import_audio;
mod presets;
mod recovery;
pub(crate) use recovery::extract as extract_take;
mod region_index;
mod startup;
mod tuning_file;
pub(crate) use startup::{Source, valid_name};
mod versions;
mod view;

// At most one wakeup for all pending mouse motion. The worker takes the
// last value before a release. This lock never reaches the audio thread.
type Audition = Arc<std::sync::Mutex<Option<(u64, Value)>>>;
#[derive(Clone)]
enum Action {
    FxWave(fx_wave::Request),
    Import(import_audio::Batch),
    Review(Value),
    SoundFont(PathBuf, String, String),
    TuningFile(Option<PathBuf>),
    MidiSource(String),
    PianoKey(Value),
    Subtitles(cues::Change),
    Branch(String, bool),
    Sample(Audition),
    Observe(Vec<(String, String, bool)>),
    Displays(u64, Vec<(String, String, u64)>),
    InputLevels(Option<bool>),
    Load(Value),
    Response(u64, Value),
    Keyboard(Vec<[u8; 3]>),
    Midnam(u64, Value),
    Trace(u64, Value),
    Spectrum(Value),
    MeterOptions(Value),
    Release(u64, Value),
    Remote(Request),
    Film(&'static str),
    Frame(bool),
    Seek(i64),
    Transient(Value),
    Cue(usize),
    CueSegment(usize, cues::Segment, u32, Option<Arc<[usize]>>),
    Step(i8),
    Lead(u32),
    Scope(String),
    Visible(bool),
    Play(bool),
    Control(Value),
    Stop,
    AbortCapture,
    Record(
        String,
        Option<String>,
        bool,
        Option<&'static str>,
        Vec<(String, u32)>,
    ),
    Music(Value),
    Console(Value),
    Clip(Value),
    Locate(i64),
    Scene(i32),
    Gain(String, f64),
    Mute(String, bool),
    AutoPlay(bool),
    Export(Option<Value>),
    Undo,
    Redo,
    Save,
    Ports,
    Output([String; 2]),
    Restart,
    Close,
}
enum Event {
    FxWave(fx_wave::Reply),
    Workspace(Request),
    Copy(PathBuf),
    State(Box<State>),
    Displays(u64, Vec<(String, u64, Tile, usize)>),
    Meter(engine::LiveMeter, std::time::Instant),
    Offline(String),
    Done(String),
    TakeSaved(String),
    Preset(Value),
    Inputs(Value),
    Load(Value),
    Response(u64, Value),
    KeyError,
    PianoKeyError(&'static str),
    Midnam(u64, Value),
    Trace(u64, Value),
    SpectrumError(u64),
    MeterOptions(bool),
    Failed(String),
    Verified,
}

type Tile = (Arc<gpui::RenderImage>, f32);
type Inline = std::collections::BTreeMap<String, Tile>;
fn previews(engine: &mut Engine, snap: &Snapshot) -> DawResult<Arc<Inline>> {
    Ok(Arc::new(
        engine
            .console_displays(&snap.version)?
            .into_iter()
            .filter_map(|(id, encoded)| Some((id, decode_tile(&encoded)?)))
            .collect(),
    ))
}
fn tile_pixels(encoded: &str) -> Option<Vec<u8>> {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use flate2::{Decompress, FlushDecompress, Status};
    const ROW: usize = 208 * 4;
    const MAX: usize = 208 * ROW;
    if encoded.len() > MAX.div_ceil(3) * 4 + 2 {
        return None;
    }
    let raw = if let Some(packed) = encoded.strip_prefix("z:") {
        let data = BASE64_STANDARD.decode(packed).ok()?;
        let mut pixels = Vec::with_capacity(MAX + 1);
        let mut codec = Decompress::new(true);
        if codec
            .decompress_vec(&data, &mut pixels, FlushDecompress::Finish)
            .ok()?
            != Status::StreamEnd
            || codec.total_in() != data.len() as u64
        {
            return None;
        }
        pixels
    } else {
        BASE64_STANDARD.decode(encoded).ok()?
    };
    (!raw.is_empty() && raw.len() <= MAX && raw.len().is_multiple_of(ROW)).then_some(raw)
}
#[test]
fn displays_require_complete_capped_bgra_rows() {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    for n in [0, 1, 208 * 4, 208 * 208 * 4, 209 * 208 * 4] {
        let pixels = vec![173; n];
        let mut z = ZlibEncoder::new(vec![], Compression::fast());
        z.write_all(&pixels).unwrap();
        let data = z.finish().unwrap();
        let want = (n == 208 * 4 || n == 208 * 208 * 4).then_some(&pixels);
        assert_eq!(tile_pixels(&BASE64_STANDARD.encode(&pixels)).as_ref(), want);
        let compressed = |d: &[u8]| format!("z:{}", BASE64_STANDARD.encode(d));
        assert_eq!(tile_pixels(&compressed(&data)).as_ref(), want);
        assert!(tile_pixels(&compressed(&data[..data.len() - 1])).is_none());
        assert!(tile_pixels(&compressed(&[&*data, &[0]].concat())).is_none());
    }
}
fn decode_tile(encoded: &str) -> Option<Tile> {
    let mut raw = tile_pixels(encoded)?;
    let row = 208 * 4;
    // Cairo native ARGB32, GPUI's cache expects BGRA on every platform.
    if cfg!(target_endian = "big") {
        for px in raw.as_chunks_mut::<4>().0 {
            px.reverse();
        }
    }
    let h = (raw.len() / row) as u32;
    let bitmap = image::RgbaImage::from_raw(208, h, raw)?;
    let frame = gpui::RenderImage::new([image::Frame::new(bitmap)]);
    Some((Arc::new(frame), h as f32 / 208.))
}
#[derive(Clone, serde::Serialize)]
struct PreparedFader {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mixer: bool,
    track: String,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<u32>,
}
impl PreparedFader {
    fn valid_slot(&self, music: &engine::Music) -> bool {
        let Some(slot) = self.slot.as_deref() else {
            return false;
        };
        let Some(fx) = music
            .console
            .iter()
            .find(|r| r.id == self.track && r.active)
            .and_then(|r| {
                r.slots.iter().find(|p| {
                    p.id == slot
                        && if self.mixer {
                            matches!(
                                (p.kind.as_str(), self.index),
                                ("fader", Some(1..=4)) | ("send", Some(0))
                            )
                        } else {
                            p.kind == "fx" && p.enabled
                        }
                })
            })
        else {
            return false;
        };
        let mut eligible = fx
            .controls
            .iter()
            .filter(|p| self.index.is_none_or(|i| i == p.index))
            .filter_map(|p| p.automation.as_ref())
            .peekable();
        eligible.peek().is_some()
            && eligible.all(|l| (l.play || l.points.is_empty()) && l.points.len() < 4096)
    }
    fn valid(&self, s: &State) -> bool {
        self.valid_slot(&s.music)
            || self.slot.is_none()
                && self.index.is_none()
                && s.shapes
                    .lanes
                    .get(&self.track)
                    .is_some_and(|l| l.editable && (l.enabled || l.curve.points.is_empty()))
    }
    fn start(&self) -> Value {
        let mut a = json!(self);
        a["op"] = json!("automation.pass_start");
        a
    }
}
struct State {
    midi_source: Option<(u64, Arc<engine::MidiSource>)>,
    region_index: Arc<region_index::Index>,
    pending_fader: Option<PreparedFader>,
    presets: Arc<presets::Bank>,
    versions: Arc<[String]>,
    film: Option<Arc<Value>>,
    inline: Arc<Inline>,
    music: Arc<engine::Music>,
    snap: Snapshot,
    ports: LivePorts,
    regions: Arc<[AudioRegion]>,
    shapes: Arc<clips::Map>,
    model: Arc<Session>,
    punch: Option<i64>,
    midi_take: Option<String>,
    // Channel count zero denotes the optional MIDI lane in an armed batch.
    group_take: Vec<(String, u32)>,
    cues: Option<cues::Sheet>,
    notes: Option<Arc<notes::Document>>,
}

fn readback(
    file: &Path,
    engine: &mut Engine,
    snap: &Snapshot,
) -> DawResult<(Arc<Session>, Arc<[AudioRegion]>)> {
    let s = Session::read_session(file, true)?;
    let rows = engine.regions(&snap.version)?;
    validate_readback(&s, &rows, snap)?;
    Ok((Arc::new(s), rows.into()))
}

fn validate_readback(s: &Session, rows: &[AudioRegion], snap: &Snapshot) -> DawResult<()> {
    take::check(s, rows)?;
    if s.recovery || s.rate != snap.session.rate || snap.session.transport.record_enabled {
        return Err(crate::tr(
            "Не подтверждены частота, остановка записи или очистка данных восстановления",
        )
        .into());
    }
    Ok(())
}

struct SavedView {
    model: Arc<Session>,
    regions: Arc<[AudioRegion]>,
    shapes: Arc<clips::Map>,
}

/// Only a closed, committed snapshot is eligible. XML and media validation
/// are independent of paging native region metadata. Never move the engine
/// off its owner thread, or publish a partial view when either read fails.
fn saved_view(file: &Path, engine: &mut Engine, snap: &Snapshot) -> DawResult<SavedView> {
    if file.metadata()?.len() >= 8 * 1024 * 1024 {
        let result = std::thread::scope(|scope| -> DawResult<Option<SavedView>> {
            let Ok(reader) = std::thread::Builder::new()
                .name("radour-session-reader".into())
                .spawn_scoped(scope, || Session::read_session(file, true))
            else {
                return Ok(None);
            };
            let rows = engine.regions(&snap.version)?;
            let shapes = clips::load(engine, &snap.version)?;
            let model = reader
                .join()
                .map_err(|_| crate::tr("Ошибка чтения снимка сессии"))??;
            validate_readback(&model, &rows, snap)?;
            Ok(Some(SavedView {
                model: Arc::new(model),
                regions: rows.into(),
                shapes,
            }))
        })?;
        if let Some(view) = result {
            return Ok(view);
        }
    }
    let (model, regions) = readback(file, engine, snap)?;
    Ok(SavedView {
        model,
        regions,
        shapes: clips::load(engine, &snap.version)?,
    })
}

struct Desk {
    host: PathBuf,
    render: Option<export::Render>,
    report: Option<engine::ExportReport>,
    movie: Option<crate::video::Pipe>,
    options: CueOptions,
    cue_versions: std::collections::BTreeMap<u64, Option<cues::Sheet>>,
    engine: Engine,
    state: State,
    residual: u32,
    loop_capture: bool,
    lead_capture: Option<i64>,
    changed: bool,
    xruns: u32,
    failed_takes: u64,
    last_capture_xruns: u32,
    last_capture_plugins: Option<engine::CapturePlugins>,
    capture_xruns_total: u64,
}
// Ardour may trim a MIDI region, remove it or make a right fragment.
// Only a fresh source counts as the actual take. Other tracks and the
// source-relative timing of surviving clips must remain identical.
fn midi_replacement<'a>(
    before: &[engine::Clip],
    now: &'a [engine::Clip],
    target: &str,
    discard: bool,
) -> DawResult<Vec<&'a engine::Clip>> {
    if before == now {
        return Ok(Vec::new());
    }
    if discard
        || !before
            .iter()
            .filter(|c| c.track != target)
            .eq(now.iter().filter(|c| c.track != target))
    {
        return Err(crate::tr(
            "Проверьте исходные MIDI-регионы. Изменились другие дорожки или отменённая запись",
        )
        .into());
    }
    let old: Vec<_> = before.iter().filter(|c| c.track == target).collect();
    let mut takes = vec![];
    for clip in now.iter().filter(|c| c.track == target) {
        if clip.length <= 0 {
            return Err(crate::tr("Пустая область MIDI после замены").into());
        }
        let mut originals = old.iter().filter(|c| c.source == clip.source).peekable();
        if originals.peek().is_none() {
            if old.iter().any(|c| c.id == clip.id) || !takes.is_empty() {
                return Err(crate::tr("Не удалось определить источник MIDI-дубля").into());
            }
            takes.push(clip);
        } else if !originals.any(|c| {
            c.start <= clip.start
                && c.start + c.length >= clip.start + clip.length
                && clip.start - c.start == clip.offset - c.offset
                && c.opaque == clip.opaque
                && c.muted == clip.muted
        }) {
            return Err(crate::tr("После замены сместился фрагмент MIDI").into());
        }
    }
    let Some(take) = takes.first() else {
        return Err(crate::tr("Проверьте плейлист. Нет нового MIDI-дубля").into());
    };
    for prior in old {
        if (prior.start + prior.length < take.start - 1
            || prior.start > take.start + take.length + 1)
            && !now.iter().any(|c| {
                c.id == prior.id
                    && c.source == prior.source
                    && c.start == prior.start
                    && c.length == prior.length
                    && c.offset == prior.offset
                    && c.notes == prior.notes
                    && c.cc == prior.cc
                    && c.expression == prior.expression
                    && c.programs == prior.programs
            })
        {
            return Err(crate::tr("Изменился исходный MIDI-регион за границей замены").into());
        }
    }
    Ok(takes)
}

fn take_plugin_notice(stats: Option<engine::CapturePlugins>) -> String {
    let Some(stats) = stats else {
        return String::new();
    };
    let mut hints = String::new();
    for (name, counts) in [("VST", stats.vst), ("ACE", stats.ace)] {
        if let Some(c) = counts
            && (c.skipped > 0 || c.late > 0 || c.failed > 0)
        {
            hints.push_str(&crate::i18n::message(
                "{name} за дубль · обходов {} · опозданий {} · отключено {}. ",
                &[
                    format_args!("{name}"),
                    format_args!("{}", c.skipped),
                    format_args!("{}", c.late),
                    format_args!("{}", c.failed),
                ],
            ));
        }
    }
    hints
}

#[test]
fn take_plugin_warning_distinguishes_bridge_calls_from_lost_input() {
    assert!(take_plugin_notice(None).is_empty());
    let mut report = engine::CapturePlugins {
        vst: Some(engine::PluginAudio::default()),
        ace: None,
    };
    assert!(take_plugin_notice(Some(report)).is_empty());
    report.vst.as_mut().unwrap().skipped = 2;
    let hint = take_plugin_notice(Some(report));
    assert!(hint.contains("VST") && hint.contains("обходов 2"));
    assert!(!hint.contains("ACE") && !hint.contains("XRUN"));
    report.ace = Some(engine::PluginAudio {
        late: 3,
        ..Default::default()
    });
    let hint = take_plugin_notice(Some(report));
    assert!(hint.contains("ACE") && hint.contains("опозданий 3"));
    assert!(hint.contains("VST"));
}

fn take_needs_resync(error: &engine::Error, previous: &engine::Version) -> bool {
    matches!(error, engine::Error::Rejected { code, version }
        if version.instance == previous.instance && version.revision > previous.revision &&
        matches!(code.as_str(), "capture_write_failed" | "record_restore_failed" | "recovery_required"))
}

// Only local notifications convert this rejection to text. Remote requests
// and close still receive an error instead of a successful take.
fn capture_notice(result: DawResult<String>) -> DawResult<String> {
    match result {
        Err(err) => match err.downcast_ref::<engine::Error>() {
            Some(engine::Error::Rejected { code, .. }) if code == "capture_write_failed" => {
                Ok(crate::tr("Ошибка записи на диск. Проверьте свободное место и каналы в failed-take-*/capture.json в папке сессии").into())
            }
            Some(engine::Error::Rejected { code, .. })
                if matches!(code.as_str(), "record_restore_failed" | "recovery_required") =>
            {
                Ok(edit_hint(code).expect("recording error hint").to_owned())
            }
            _ => Err(err),
        },
        other => other,
    }
}

#[test]
fn only_the_local_capture_notice_handles_a_partial_commit() {
    let rejected = |code: &str| {
        Err(engine::Error::Rejected {
            code: code.into(),
            version: engine::Version {
                instance: "test".into(),
                revision: 3,
            },
        }
        .into())
    };
    let msg = capture_notice(rejected("capture_write_failed")).unwrap();
    assert!(msg.contains("Ошибка записи") && msg.contains("capture.json"));
    for code in ["recovery_required", "record_restore_failed"] {
        let error = rejected(code).unwrap_err();
        let err = error.downcast_ref::<engine::Error>().unwrap();
        let mut previous = engine::Version {
            instance: "test".into(),
            revision: 3,
        };
        assert!(!take_needs_resync(err, &previous));
        previous.revision = 2;
        assert!(take_needs_resync(err, &previous));
        previous.instance = "other".into();
        assert!(!take_needs_resync(err, &previous));
        assert_eq!(
            capture_notice(Err(error)).unwrap(),
            edit_hint(code).unwrap()
        );
    }
    assert!(capture_notice(rejected("save_failed")).is_err());
    assert!(capture_notice(Err("host lost".into())).is_err());
}

impl Desk {
    fn open(host: &Path, file: &Path, residual: u32, options: &CueOptions) -> DawResult<Self> {
        let mut engine = Engine::open_live(host, file)?;
        let ports = engine.live_ports()?;
        let snap = engine.snapshot()?;
        let notes = notes::Document::load(&mut engine, &snap)?;
        let music = Arc::new(engine.music(&snap.version)?);
        let inline = previews(&mut engine, &snap)?;
        let SavedView {
            model,
            regions,
            shapes,
        } = saved_view(file, &mut engine, &snap)?;
        if residual > snap.session.rate / 2 {
            return Err(crate::tr("Поправка задержки больше половины секунды").into());
        }
        Ok(Self {
            host: host.to_path_buf(),
            render: None,
            report: None,
            movie: None,
            options: options.clone(),
            cue_versions: Default::default(),
            engine,
            state: State {
                midi_source: None,
                region_index: Arc::default(),
                pending_fader: None,
                versions: versions::scan(file)?,
                presets: Arc::new(presets::Bank::load()),
                film: None,
                inline,
                music,
                snap,
                ports,
                notes,
                cues: cues::Sheet::load(&model.xml, model.rate, options)?,
                model,
                regions,
                shapes,
                punch: None,
                midi_take: None,
                group_take: Vec::new(),
            },
            residual,
            loop_capture: false,
            lead_capture: None,
            changed: false,
            xruns: 0,
            failed_takes: 0,
            last_capture_xruns: 0,
            last_capture_plugins: None,
            capture_xruns_total: 0,
        })
    }
    fn publish(&mut self, tx: &SyncSender<Event>) -> DawResult<()> {
        let mut snap = self.engine.snapshot()?;
        if let Some(a) = snap.session.transport.analysis.as_mut() {
            a.export = self.report.clone();
        }
        region_index::Index::refresh(
            &mut self.state.region_index,
            &self.state.model,
            &self.state.shapes,
        );
        tx.send(Event::State(Box::new(State {
            midi_source: self.state.midi_source.clone(),
            region_index: self.state.region_index.clone(),
            pending_fader: self.state.pending_fader.clone(),
            versions: self.state.versions.clone(),
            presets: self.state.presets.clone(),
            film: self.state.film.clone(),
            inline: self.state.inline.clone(),
            music: self.state.music.clone(),
            snap,
            ports: self.state.ports.clone(),
            regions: self.state.regions.clone(),
            shapes: self.state.shapes.clone(),
            model: self.state.model.clone(),
            punch: self.state.punch,
            midi_take: self.state.midi_take.clone(),
            group_take: self.state.group_take.clone(),
            notes: self.state.notes.clone(),
            cues: self.state.cues.clone(),
        })))
        .map_err(|_| crate::tr("Окно закрыто"))?;
        Ok(())
    }
    fn update_disk(&mut self) -> DawResult<()> {
        let state = &mut self.state;
        let view = saved_view(&state.model.file, &mut self.engine, &state.snap)?;
        state.model = view.model;
        state.shapes = view.shapes;
        state.regions = view.regions;
        self.changed = false;
        Ok(())
    }
    fn finish(&mut self) -> DawResult<String> {
        self.finish_capture(false)
    }
    fn finish_capture(&mut self, discard: bool) -> DawResult<String> {
        let message = self.commit_capture(discard)?;
        if discard {
            return Ok(message);
        }
        let plugins = take_plugin_notice(self.last_capture_plugins);
        if self.last_capture_xruns > 0 {
            Ok(crate::i18n::message(
                "XRUN при записи ×{}. Проверьте дубль на пропуски. {plugins}{message}",
                &[
                    format_args!("{}", self.last_capture_xruns),
                    format_args!("{plugins}"),
                    format_args!("{message}"),
                ],
            ))
        } else {
            Ok(format!("{plugins}{message}"))
        }
    }
    fn commit_capture(&mut self, discard: bool) -> DawResult<String> {
        let at = self.state.punch.ok_or(crate::tr("Запись не запущена"))?;
        let before = self.state.regions.clone();
        let before_music = self.state.music.clone();
        let music = &self.state.music;
        let expected = music
            .punch_range
            .as_ref()
            .filter(|_| music.punch_in)
            .map_or(at, |m| m.frame);
        let result = if discard {
            self.engine.abort_record()
        } else {
            self.engine.finish_record()
        };
        self.state.snap = match result {
            Ok(snap) => {
                self.xruns = snap.session.transport.xruns;
                if !discard {
                    self.last_capture_xruns = snap.session.transport.capture_xruns;
                    self.last_capture_plugins =
                        snap.session.transport.capture_plugins.as_deref().copied();
                    self.capture_xruns_total += u64::from(self.last_capture_xruns);
                }
                snap
            }
            Err(e @ engine::Error::Rejected { .. })
                if take_needs_resync(&e, &self.state.snap.version) =>
            {
                // Errors after committing healthy tracks advance the revision. Resync
                // before accepting another command, even when the stop was automatic.
                self.failed_takes = self.failed_takes.saturating_add(1);
                self.state.snap = self.engine.snapshot()?;
                self.state.punch = None;
                self.lead_capture = None;
                self.loop_capture = false;
                self.state.group_take.clear();
                self.state.midi_take = None;
                self.update_disk()?;
                self.state.music = Arc::new(self.engine.music(&self.state.snap.version)?);
                self.state.ports = self.engine.live_ports()?;
                return Err(e.into());
            }
            Err(e) => return Err(e.into()),
        };
        self.state.punch = None;
        self.update_disk()?;
        self.state.music = Arc::new(self.engine.music(&self.state.snap.version)?);
        let lead = self.lead_capture.take();
        let after = &self.state.regions;
        let group = std::mem::take(&mut self.state.group_take);
        let mut midi_notes = 0;
        if let Some(target) = self.state.midi_take.take() {
            let new = if group.is_empty() && before_music.record_mode == "replace" {
                if before.as_ref() != after.as_ref() {
                    return Err(crate::tr("Изменились аудиорегионы при замене MIDI").into());
                }
                midi_replacement(
                    &before_music.clips,
                    &self.state.music.clips,
                    &target,
                    discard,
                )?
            } else {
                let mut old: std::collections::HashMap<_, _> =
                    before_music.clips.iter().map(|c| (&c.id, c)).collect();
                let now = &self.state.music.clips;
                let mut new = Vec::new();
                for clip in now {
                    if let Some(previous) = old.remove(&clip.id) {
                        if previous != clip {
                            return Err(crate::tr(
                                "Исходная MIDI-область изменилась во время записи",
                            )
                            .into());
                        }
                    } else {
                        new.push(clip);
                    }
                }
                if (group.is_empty() && before.as_ref() != after.as_ref())
                    || !old.is_empty()
                    || (discard && !new.is_empty())
                    || new.iter().any(|c| c.track != target || c.length <= 0)
                {
                    return Err(crate::tr(
                        "Проверьте MIDI-дубль и исходные области в рабочей копии",
                    )
                    .into());
                }
                new
            };
            midi_notes = new.iter().map(|c| c.notes.len()).sum::<usize>();
            if group.is_empty() {
                self.loop_capture = false;
                self.state.ports = self.engine.live_ports()?;
                self.state.snap.session.transport =
                    self.engine.seek(&self.state.snap.version, at)?;
                return Ok(if new.is_empty() {
                    if discard {
                        crate::tr("Дубль MIDI отменён").into()
                    } else {
                        crate::tr("Нет новых событий MIDI").into()
                    }
                } else {
                    crate::i18n::message(
                        "Записано MIDI   ·   областей {}   ·   нот {midi_notes}",
                        &[format_args!("{}", new.len()), format_args!("{midi_notes}")],
                    )
                });
            }
        }
        let old: std::collections::HashMap<_, _> = before.iter().map(|r| (&r.id, r)).collect();
        if (discard || self.state.music.punch_in || lead.is_some())
            && after.len() == old.len()
            && after.iter().all(|r| old.get(&r.id).copied() == Some(r))
        {
            self.state.ports = self.engine.live_ports()?;
            self.state.snap.session.transport = self.engine.seek(&self.state.snap.version, at)?;
            self.loop_capture = false;
            return Ok(if discard {
                crate::tr("Текущая запись отменена")
            } else if lead.is_some() {
                crate::tr("Остановлено до входа. Новый дубль не создан")
            } else {
                crate::tr("Остановлено до врезки. Новый дубль не создан")
            }
            .into());
        }
        let loops = std::mem::take(&mut self.loop_capture);
        if after.len() <= old.len()
            || (!loops && group.is_empty() && after.len() != old.len() + 1)
            || after.iter().filter(|r| old.get(&r.id) == Some(r)).count() != old.len()
        {
            return Err(
                crate::tr("После записи изменились исходные регионы. Проверьте копию").into(),
            );
        }
        if !group.is_empty() {
            let mut rows: std::collections::HashMap<_, Vec<_>> = group
                .iter()
                .filter(|p| p.1 > 0)
                .map(|p| (p.0.as_str(), Vec::new()))
                .collect();
            for region in after.iter().filter(|r| !old.contains_key(&r.id)) {
                rows.get_mut(region.track_id.as_str())
                    .ok_or(crate::tr("Неожиданная дорожка в групповом дубле"))?
                    .push(region);
            }
            if discard
                || rows
                    .values()
                    .any(|lane| lane.is_empty() || (!loops && lane.len() != 1))
            {
                return Err(crate::tr("Проверьте число дублей на каждой дорожке").into());
            }
            let mut warnings = 0;
            let mut regions = 0;
            for lane in rows.values_mut() {
                lane.sort_by_key(|r| r.offset);
                let mut offset = i64::from(self.residual) + lead.unwrap_or(0);
                for r in lane {
                    if r.start != expected
                        || r.offset != offset
                        || r.length <= 0
                        || r.start + r.length > self.state.snap.session.end
                    {
                        warnings += 1;
                    }
                    regions += 1;
                    offset += r.length;
                }
            }
            self.state.ports = self.engine.live_ports()?;
            self.state.snap.session.transport = self.engine.seek(&self.state.snap.version, at)?;
            return Ok(if warnings > 0 {
                crate::i18n::message(
                    "Групповой дубль сохранён. Проверьте границы {warnings} из {regions} аудиорегионов",
                    &[format_args!("{warnings}"), format_args!("{regions}")],
                )
            } else {
                crate::i18n::message(
                    "Дорожек {}   ·   аудиорегионов {regions}   ·   нот MIDI {midi_notes}",
                    &[
                        format_args!("{}", group.len()),
                        format_args!("{regions}"),
                        format_args!("{midi_notes}"),
                    ],
                )
            });
        }
        if loops {
            let marker = self
                .state
                .music
                .cycle
                .as_ref()
                .ok_or(crate::tr("Пропали границы петли"))?;
            let span = marker.end - marker.frame;
            let mut rows: Vec<_> = after.iter().filter(|r| !old.contains_key(&r.id)).collect();
            rows.sort_by_key(|r| r.offset);
            let aligned = rows.iter().enumerate().all(|(i, r)| {
                r.track_id == rows[0].track_id
                    && r.start == marker.frame
                    && r.offset == span * i as i64 + i64::from(self.residual)
                    && r.length > 0
                    && r.length <= span
                    && (i + 1 == rows.len() || r.length == span)
            });
            self.state.ports = self.engine.live_ports()?;
            self.state.snap.session.transport = self.engine.seek(&self.state.snap.version, at)?;
            return Ok(if aligned {
                crate::i18n::message(
                    "Сохранено проходов {}   ·   последний {} отсч.",
                    &[
                        format_args!("{}", rows.len()),
                        format_args!("{}", rows.last().unwrap().length),
                    ],
                )
            } else {
                crate::i18n::message(
                    "Сохранено проходов {}. Проверьте границы и компенсацию задержки",
                    &[format_args!("{}", rows.len())],
                )
            });
        }
        let r = after
            .iter()
            .find(|r| !old.contains_key(&r.id))
            .ok_or(crate::tr("Нет нового региона"))?;
        if r.length <= 0
            || r.start + r.length > self.state.snap.session.end
            || r.offset != i64::from(self.residual) + lead.unwrap_or(0)
        {
            return Err(crate::tr("Проверьте границы дубля в рабочей копии").into());
        }
        let msg = if r.start != expected {
            crate::i18n::message(
                "Проверьте дубль. Начало записи сместилось на {:+} отсч. Сохранена фактическая позиция {}",
                &[
                    format_args!("{:+}", r.start - expected),
                    format_args!("{}", r.start),
                ],
            )
        } else {
            crate::i18n::message(
                "Дубль сохранён   ·   {} отсчётов   ·   начало {}",
                &[format_args!("{}", r.length), format_args!("{}", r.start)],
            )
        };
        self.state.ports = self.engine.live_ports()?;
        self.state.snap.session.transport = self.engine.seek(&self.state.snap.version, at)?;
        Ok(msg)
    }
    fn finish_fader(&mut self, cancel: bool) -> DawResult<String> {
        let prior = &self.state.snap.version;
        let over_limit = match self
            .engine
            .control(prior, json!({"op":"automation.pass_end","cancel":cancel}))
        {
            Ok(_) => false,
            Err(engine::Error::Rejected { code, .. }) if code == "curve_limit" => true,
            Err(e) => return Err(e.into()),
        };
        let snap = self.engine.snapshot()?;
        let changed = snap.version.revision != prior.revision;
        self.state.shapes = clips::load(&mut self.engine, &snap.version)?;
        self.state.music = Arc::new(self.engine.music(&snap.version)?);
        self.state.snap = snap;
        self.changed |= changed;
        Ok(if over_limit {
            crate::tr("Не удалось сохранить все точки. Восстановлена исходная автоматизация")
        } else if changed {
            crate::tr("Автоматизация записана  ·  Ctrl+Z отменяет проход")
        } else if cancel {
            crate::tr("Запись автоматизации отменена")
        } else {
            crate::tr("Автоматизация не изменилась")
        }
        .into())
    }
    fn prepare_fader(&mut self, a: &Value) -> DawResult<String> {
        let track = a["track"].as_str().ok_or("track")?;
        let mode = a["mode"].as_str().ok_or("mode")?;
        let slot = a["slot"].as_str().map(str::to_owned);
        let index = a["index"].as_u64().map(u32::try_from).transpose()?;
        let plan = PreparedFader {
            mixer: a["mixer"] == true,
            track: track.to_owned(),
            mode: mode.to_owned(),
            slot,
            index,
        };
        if mode == "none" {
            if self
                .state
                .pending_fader
                .as_ref()
                .is_some_and(|p| p.track == track && p.slot == plan.slot && p.index == plan.index)
            {
                self.state.pending_fader = None;
            }
            return Ok(crate::tr("Подготовка автоматизации снята").into());
        }
        let t = &self.state.snap.session.transport;
        if !matches!(mode, "touch" | "latch" | "write")
            || !t.stopped
            || t.adjusting
            || t.record_enabled
            || t.exporting()
            || !t
                .analysis
                .as_ref()
                .is_some_and(|a| !a.loop_play && !a.range_play && a.row < 0)
            || !plan.valid(&self.state)
        {
            return Err(
                crate::tr("Остановите транспорт и выберите доступный параметр. Для существующей кривой включите чтение").into(),
            );
        }
        self.state.pending_fader = Some(plan);
        Ok(crate::i18n::message(
            "Подготовлен {mode}  ·  пробел начинает проход, Esc отменяет",
            &[format_args!("{mode}")],
        ))
    }
    fn execute(&mut self, cmd: Action) -> DawResult<String> {
        if self.state.snap.session.transport.fader_pass().is_some() {
            match &cmd {
                Action::Play(false) | Action::Stop => return self.finish_fader(false),
                Action::Control(a) if a["op"] == "automation.pass_end" => {
                    return self.finish_fader(a["cancel"].as_bool().ok_or("cancel")?);
                }
                Action::Control(a) if a["op"] == "automation.touch" => {}
                _ => return Err(crate::tr("Сначала завершите проход автоматизации").into()),
            }
        }
        if self.state.punch.is_some() {
            return if matches!(cmd, Action::Stop | Action::AbortCapture) {
                self.finish_capture(matches!(cmd, Action::AbortCapture))
            } else {
                Err(crate::tr("Идёт запись").into())
            };
        }
        if let Action::Review(change) = cmd {
            return self.change_note(change);
        }
        if let Action::Subtitles(change) = cmd {
            return self.change_cues(change);
        }
        if let Action::CueSegment(i, action, tail, expected) = cmd {
            let sheet = self.state.cues.as_ref().ok_or(crate::tr("Нет субтитров"))?;
            if expected.is_some_and(|ids| !Arc::ptr_eq(&ids, &sheet.ids)) {
                return Err(crate::tr("Список реплик изменился").into());
            }
            use cues::Segment::*;
            let range = matches!(action, Loop | Punch);
            let (a, b) = sheet.span(
                i,
                self.state.snap.session.end,
                (action == Context).then_some(tail),
            )?;
            if range && !self.state.snap.session.transport.stopped {
                return Err(crate::tr("Остановите транспорт для изменения границ").into());
            }
            let op = match action {
                Loop => "transport.set_loop",
                Punch => "transport.set_punch",
                Listen | Context => "transport.play_range",
            };
            let args = json!({"op":op,"start":a,"end":b});
            self.execute(if range {
                Action::Music(args)
            } else {
                Action::Control(args)
            })?;
            if let Some(sheet) = self.state.cues.as_mut() {
                sheet.anchor(i, (!range).then_some(b));
            }
            let text = match action {
                Loop => crate::tr("Границы петли"),
                Punch => crate::tr("Границы врезки"),
                _ => crate::tr("Прослушивание"),
            };
            return Ok(crate::i18n::message(
                "{text}   ·   реплика {}   ·   {a}…{b}",
                &[
                    format_args!("{text}"),
                    format_args!("{}", i + 1),
                    format_args!("{a}"),
                    format_args!("{b}"),
                ],
            ));
        }
        if let Action::Control(ref a) = cmd
            && a["op"] == "automation.prepare"
        {
            return self.prepare_fader(a);
        }
        // Only a deliberate Play starts a prepared pass. Cue jumps, range
        // auditions, record, shuttle and loop never implicitly write gains.
        if let Some(p) = &self.state.pending_fader
            && matches!(cmd, Action::Play(true))
        {
            return self.execute(Action::Control(p.start()));
        }
        if matches!(
            cmd,
            Action::Branch(..) | Action::Record(..) | Action::Import(_) | Action::Scene(_)
        ) {
            self.state.pending_fader = None;
        }
        if let Action::SoundFont(path, route, slot) = cmd {
            if !self
                .engine
                .hello()
                .ops
                .iter()
                .any(|op| op == "console.soundfont")
            {
                return Err(crate::tr("Эта сборка движка не поддерживает ACE Fluid Synth").into());
            }
            let file = import_audio::stage_soundfont(&self.state.model.file, &path)?;
            return self.execute(Action::Console(
                json!({"op":"console.soundfont","route":route,"slot":slot,"file":file}),
            ));
        }
        if let Action::Import(batch) = cmd {
            return self.import_audio(batch);
        }
        if let Action::Branch(name, activate) = cmd {
            return self.branch(&name, activate);
        }
        if let Action::Console(ref edit) = cmd
            && edit["op"] == "console.preset"
        {
            return self.preset_command(edit);
        }
        if let Action::Export(plan) = cmd {
            return self.export_audio(plan);
        }
        if let Action::Film(edit) = cmd {
            self.cut(edit)?;
            return Ok(crate::tr("Монтаж и микс сохранены в рабочей копии").into());
        }
        let snap = &mut self.state.snap;
        let ver = &snap.version;
        let mut msg = String::new();
        match cmd {
            Action::Console(edit) if edit["op"] == "console.windows_refresh" => {
                *snap = self.engine.console_edit(ver, edit)?;
                self.state.music = Arc::new(self.engine.music(&snap.version)?);
                msg = crate::tr("Windows VST доступны в микшере").into();
            }
            Action::Console(edit) if edit["op"] == "console.meter_reset" => {
                *snap = self.engine.console_edit(ver, edit)?;
                msg = crate::tr("Максимумы сброшены").into();
            }
            Action::Record(input, target, loops, lead, group) => {
                if self.state.music.record_mode == "replace"
                    && (loops || input != "@MIDI" || !group.is_empty())
                {
                    return Err(crate::tr("Для замены выберите одну MIDI-дорожку без петли. Для групп и аудио включите наложение").into());
                }
                if loops && snap.session.transport.rolling {
                    snap.session.transport = self.engine.stop()?;
                } else if snap.session.transport.rolling
                    && let Some(sheet) = &self.state.cues
                    && let Some(index) = sheet.selected
                {
                    let (_, _, locate) = sheet.bounds(index);
                    self.engine.stop()?;
                    snap.session.transport = self.engine.seek(ver, locate)?;
                } else if snap.session.transport.rolling {
                    let at = snap.session.transport.sample;
                    self.engine.stop()?;
                    snap.session.transport = self.engine.seek(ver, at)?;
                }
                let at = if loops {
                    self.state
                        .music
                        .cycle
                        .as_ref()
                        .ok_or(crate::tr("Задайте границы петли"))?
                        .frame
                } else {
                    snap.session.transport.sample
                };
                let midi = input == "@MIDI";
                let residual = if midi { 0 } else { self.residual };
                let midi_target = target.clone().filter(|_| midi).or_else(|| {
                    group
                        .iter()
                        .find(|(_, width)| *width == 0)
                        .map(|p| p.0.clone())
                });
                *snap = if let Some(tag) = lead {
                    self.engine
                        .record_with_lead(ver, &input, target.as_deref(), tag, residual)?
                } else if loops {
                    self.engine
                        .record_cycles(ver, &input, target.as_deref(), residual)?
                } else if let Some(track) = target {
                    self.engine.record_on(ver, &input, &track, residual)?
                } else {
                    self.engine.record(ver, &input, residual)?
                };
                self.state.midi_take = midi_target;
                self.state.group_take = group;
                self.lead_capture = lead.map(|_| {
                    snap.session
                        .transport
                        .analysis
                        .as_ref()
                        .map_or(0, |a| a.record_lead)
                });
                self.loop_capture = loops;
                self.state.punch = Some(at);
                msg = crate::i18n::message(
                    "Запись с {}   ·   Стоп и сохранение пробелом",
                    &[format_args!(
                        "{}",
                        if midi {
                            crate::tr("MIDI-входа")
                        } else if !self.state.group_take.is_empty() {
                            crate::tr("нескольких дорожек")
                        } else if input.starts_with("@CHANNELS:") {
                            crate::tr("подключённых входов дорожки")
                        } else {
                            &input
                        }
                    )],
                );
            }
            Action::Scene(slot) => {
                *snap = self.engine.scene(ver, slot)?;
                msg = if slot < 0 {
                    crate::tr("Сцены остановлены").into()
                } else {
                    crate::i18n::message(
                        "Сцена {}   ·   запуск по сетке Ardour",
                        &[format_args!("{}", slot + 1)],
                    )
                };
            }
            Action::Control(cmd) => {
                if cmd["op"] == "automation.pass_start" {
                    msg =
                        crate::tr("Автоматизация  ·  пробел завершает проход, Esc отменяет").into();
                }
                let clear_punch = cmd["op"] == "transport.loop"
                    && cmd["enabled"] == true
                    && (self.state.music.punch_in || self.state.music.punch_out);
                let disarm = matches!(
                    cmd["op"].as_str(),
                    Some(
                        "automation.pass_start"
                            | "transport.loop"
                            | "transport.shuttle"
                            | "transport.preroll"
                            | "transport.play_from"
                            | "transport.play_range"
                    )
                );
                snap.session.transport = self.engine.control(ver, cmd)?;
                if disarm {
                    self.state.pending_fader = None;
                }
                if clear_punch {
                    // Enabling a loop unsets both punch flags inside libardour.
                    self.state.music = Arc::new(self.engine.music(ver)?);
                    self.changed = true;
                }
            }
            Action::AbortCapture => return Ok(crate::tr("Запись уже остановлена").into()),
            Action::Play(true) => snap.session.transport = self.engine.play(ver)?,
            Action::Play(false) | Action::Stop => snap.session.transport = self.engine.stop()?,
            Action::Frame(next) => {
                if snap.session.transport.rolling {
                    return Err(crate::tr("Сначала остановите транспорт").into());
                }
                let film = self
                    .state
                    .film
                    .as_ref()
                    .ok_or(crate::tr("Нет связанного монтажа"))?;
                let pos = film::step(film, snap.session.transport.sample, next)?;
                return self.execute(Action::Seek(pos));
            }
            Action::Locate(tick) => {
                let frame = self.engine.frame_at_tick(ver, tick)?;
                return self.execute(Action::Seek(frame));
            }
            Action::Transient(query) => {
                let report = self
                    .engine
                    .analyze_regions(ver, "clip.next_transient", query)?;
                let frame = report["frame"]
                    .as_i64()
                    .ok_or(crate::tr("Дальше атак нет"))?;
                return self.execute(Action::Seek(frame));
            }
            Action::Seek(pos) => {
                if !(0..=snap.session.end).contains(&pos) {
                    return Err(crate::tr("Позиция вне сессии").into());
                }
                let rolling = snap.session.transport.rolling;
                if !snap.session.transport.stopped {
                    snap.session.transport = self.engine.stop()?;
                }
                snap.session.transport = self.engine.seek(ver, pos)?;
                if rolling && pos < snap.session.end {
                    snap.session.transport = self.engine.play(ver)?;
                }
                if let Some(cues) = &mut self.state.cues {
                    cues.selected = None;
                }
            }
            Action::Cue(_)
            | Action::Lead(_)
            | Action::Scope(_)
            | Action::Step(_)
            | Action::Visible(_) => {
                let sheet = self.state.cues.as_mut().ok_or(crate::tr("Нет субтитров"))?;
                match cmd {
                    Action::Scope(id) => {
                        let name = if id.is_empty() {
                            ""
                        } else {
                            &snap
                                .session
                                .tracks
                                .iter()
                                .find(|t| t.id == id)
                                .ok_or(crate::tr("Нет такой дорожки"))?
                                .name
                        };
                        sheet.scope(&id, name)?;
                        return Ok(crate::i18n::message(
                            "Реплик в выборке   ·   {}",
                            &[format_args!("{}", sheet.ids.len())],
                        ));
                    }
                    Action::Visible(v) => {
                        sheet.visible = v;
                        return Ok(String::new());
                    }
                    Action::Lead(ms) => {
                        sheet.lead = ms.min(30000);
                        return Ok(String::new());
                    }
                    _ => (),
                }
                let k = match cmd {
                    Action::Cue(i) if i < sheet.ids.len() => i,
                    Action::Step(dir) => sheet
                        .choose(snap.session.transport.sample, dir)
                        .ok_or(crate::tr("Нет реплики в этом направлении"))?,
                    _ => return Err(crate::tr("Нет такой реплики").into()),
                };
                let (from, to, locate) = sheet.bounds(k);
                if locate > snap.session.end {
                    return Err(crate::tr("Реплика за пределами сессии").into());
                }
                // After a bounded audition the speed can be zero while JACK still
                // finishes its locate. Wait for the same barrier required by seek.
                if !snap.session.transport.stopped {
                    snap.session.transport = self.engine.stop()?;
                }
                snap.session.transport = self.engine.seek(ver, locate)?;
                sheet.anchor(k, None);
                if snap.session.transport.auto_play && locate < snap.session.end {
                    snap.session.transport = self.engine.play(ver)?;
                }
                msg = crate::i18n::message(
                    "Реплика {} из {}   ·   {}…{} отсч.   ·   {}",
                    &[
                        format_args!("{}", k + 1),
                        format_args!("{}", sheet.ids.len()),
                        format_args!("{}", from),
                        format_args!("{}", to),
                        format_args!("{}", sheet.row(k).text.replace('\n', " ")),
                    ],
                );
            }
            Action::Save => {
                *snap = self.engine.save(ver)?;
                self.state.music = Arc::new(self.engine.music(&snap.version)?);
                self.update_disk()?;
                msg = crate::tr("Рабочая копия сохранена").into();
            }
            Action::MidiSource(clip) => {
                let source = self.engine.music_source(ver, json!({"clip":clip}))?;
                self.state.midi_source = Some((ver.revision, Arc::new(source)));
            }
            Action::TuningFile(file) => {
                if !self
                    .engine
                    .hello()
                    .ops
                    .iter()
                    .any(|op| op == "music.tuning")
                {
                    return Err(crate::tr("Для чтения Scala обновите движок").into());
                }
                if let Some(path) = file {
                    let name = tuning_file::stage(&self.state.model.file, &path)?;
                    msg = crate::i18n::message(
                        "{name} в Import · выберите файл и примените строй",
                        &[format_args!("{name}")],
                    );
                }
                self.state.music = Arc::new(self.engine.music(ver)?);
            }
            Action::Ports => {
                self.state.ports = self.engine.live_ports()?;
                // JACK clients can change wiring or disappear outside this window.
                // Refresh both axes and cells, even when the revision did not move.
                self.state.music = Arc::new(self.engine.music(ver)?);
                let p = &self.state.ports;
                msg = crate::i18n::message(
                    "Аудиовходов {}   ·   Стереопар {}   ·   MIDI {} → {}",
                    &[
                        format_args!("{}", p.inputs.len()),
                        format_args!("{}", p.pairs.len()),
                        format_args!("{}", p.midi_sources.len() + p.midi_inputs.len()),
                        format_args!("{}", p.midi_sinks.len() + p.midi_outputs.len()),
                    ],
                );
                if !p.pairs.contains(&p.active_output) {
                    msg += crate::tr("   ·   Выберите доступный выход");
                }
            }
            Action::Output(pair) => {
                self.state.ports = self.engine.live_output(&pair)?;
                msg = crate::i18n::message(
                    "Выход мастера   ·   {}   /   {}",
                    &[format_args!("{}", pair[0]), format_args!("{}", pair[1])],
                );
            }
            Action::Console(edit)
                if edit["op"] == "console.curve_splice" && edit["mode"] == "copy" =>
            {
                *snap = self.engine.console_edit(ver, edit)?;
                msg = crate::tr("Автоматизация скопирована   ·   Ctrl+V на совместимой полосе")
                    .into();
            }
            Action::Clip(edit)
                if matches!(
                    edit["op"].as_str(),
                    Some("clip.splice" | "automation.splice")
                ) && edit["mode"] == "copy" =>
            {
                *snap = self.engine.clip_edit(ver, edit)?;
                msg = crate::tr("Огибающая скопирована   ·   Ctrl+V на совместимой полосе").into();
            }
            Action::Clip(edit) if edit["op"] == "automation.follow" => {
                *snap = self.engine.clip_edit(ver, edit)?;
                msg = if snap.session.follow_regions {
                    crate::tr("Автоматизация следует за регионами")
                } else {
                    crate::tr("Автоматизация остаётся на месте")
                }
                .into();
            }
            Action::Clip(edit)
                if matches!(edit["op"].as_str(), Some("clip.collect" | "clip.stash"))
                    && edit["cut"] == false
                    || ((edit["op"] == "clip.selection" || edit["op"] == "clip.objects")
                        && edit["mode"] == "copy") =>
            {
                // Copy has no effect on the session or undo history.
                *snap = self.engine.clip_edit(ver, edit)?;
                msg = crate::tr("Аудио скопировано   ·   Ctrl+V вставит у головки").into();
            }
            Action::Restart | Action::Close => {
                return Err(crate::tr("Закрытие выполняется локально").into());
            }
            _ => {
                let clock = matches!(&cmd,Action::Music(a) if a["op"]=="music.clock");
                let topology = matches!(&cmd,Action::Console(a) if a["op"]=="console.room" || a["op"]=="console.create" || a["op"]=="console.create_at" || a["op"]=="device.create_pair" || a["op"]=="console.duplicate" || a["op"]=="console.remove_tracks" || a["op"]=="console.playlist" || a["op"]=="console.playlists" || a["op"]=="console.freeze")
                    || matches!(&cmd,Action::Clip(a) if (a["op"]=="clip.import_batch" || a["op"]=="clip.import_stamped") && a["track"]=="new");
                // The processor list and the clip overlay expose the same GainControl.
                // Match by processor ID. Plugin port 0 and send gain are unrelated.
                let fader_curve = matches!(&cmd,Action::Console(a)
                    if a["op"].as_str().is_some_and(|op|op.starts_with("console.curve_"))
                    && a["index"]==0
                    && self.state.music.console.iter().any(|r|a["route"]==r.id && r.slots.iter().any(|p|p.kind=="fader" && a["slot"]==p.id)));
                let audio = topology
                    || fader_curve
                    || matches!(&cmd,Action::Console(a) if matches!(a["op"].as_str(),Some("console.vca_assign"|"console.insert_mode"|"console.curve_mode")))
                    || matches!(&cmd,Action::Music(a) if a["op"]=="arrangement.edit" || (a["op"]=="session.option" && matches!(a["key"].as_str(),Some("show_fades"|"region_fades"))))
                    || matches!(&cmd, Action::Clip(_) | Action::Undo | Action::Redo);
                let refresh = topology
                    || matches!(&cmd, Action::Undo | Action::Redo)
                    || matches!(&cmd,Action::Console(a) if matches!(a["op"].as_str(),Some("console.mix_recall"|"console.parameter"|"console.value"|"console.values"|"console.enable"|"console.insert"|"console.insert_chain"|"console.clone"|"console.insert_at"|"console.clone_at"|"console.remove")));
                let previous_review = snap.session.review_version;
                let previous_cues = snap.session.cue_version;
                *snap = match cmd {
                    Action::Clip(edit) => self.engine.clip_edit(ver, edit)?,
                    Action::Console(edit) => self.engine.console_edit(ver, edit)?,
                    Action::Music(edit) => self.engine.music_edit(ver, edit)?,
                    Action::Mute(id, muted) => self.engine.set_mute(ver, &id, muted)?,
                    Action::AutoPlay(value) => self.engine.set_auto_play(ver, value)?,
                    Action::Gain(id, linear) => self.engine.set_gain(ver, &id, linear)?,
                    Action::Undo => self.engine.undo_gain(ver)?,
                    Action::Redo => self.engine.redo_gain(ver)?,
                    _ => unreachable!(),
                };
                if snap.session.review_version != previous_review {
                    self.state.notes = notes::Document::load(&mut self.engine, snap)?;
                }
                if snap.session.cue_version != previous_cues {
                    self.state.cues = self
                        .cue_versions
                        .get(&snap.session.cue_version)
                        .ok_or(crate::tr("Нет версии реплик"))?
                        .clone();
                }
                if clock {
                    return Ok(crate::tr("MIDI Clock   ·   выход JACK только в этом окне").into());
                }
                self.changed = true;
                let music = Arc::new(self.engine.music(&snap.version)?);
                if let Some(sheet) = &mut self.state.cues
                    && !sheet.scope.is_empty()
                    && let Some(route) = music.console.iter().find(|r| r.id == sheet.scope)
                    && self
                        .state
                        .music
                        .console
                        .iter()
                        .any(|r| r.id == route.id && r.name != route.name)
                {
                    let (lead, visible) = (sheet.lead, sheet.visible);
                    sheet.scope(&route.id, &route.name)?;
                    sheet.lead = lead;
                    sheet.visible = visible;
                }
                self.state.music = music;
                if self
                    .state
                    .pending_fader
                    .as_ref()
                    .is_some_and(|p| p.slot.is_some() && !p.valid_slot(&self.state.music))
                {
                    self.state.pending_fader = None;
                }
                if audio {
                    self.state.pending_fader = None;
                    let rows = self.engine.regions(&snap.version)?;
                    let shapes = clips::load(&mut self.engine, &snap.version)?;
                    let changed_tracks = topology
                        || self.state.model.tracks.len()
                            != snap.session.tracks.iter().filter(|t| t.audio).count();
                    if changed_tracks
                        || self.state.regions.as_ref() != rows.as_slice()
                        || self.state.shapes != shapes
                    {
                        let model = Arc::make_mut(&mut self.state.model);
                        if changed_tracks {
                            model.project_tracks(&snap.session.tracks, &self.state.music.console);
                        }
                        model.rendered_sources(&shapes.rendered)?;
                        model.reflect(&rows, |id| {
                            shapes
                                .get(id)
                                .map(|s| (s.name.as_str(), s.sources.as_slice(), s.locked))
                        })?;
                        take::check(model, &rows)?;
                        self.state.regions = rows.into();
                        self.state.shapes = shapes;
                    }
                }
                if refresh {
                    self.state.inline = previews(&mut self.engine, snap)?;
                    self.state.ports = self.engine.live_ports()?;
                }
                msg = crate::tr("Изменения в рабочей копии   ·   Ctrl+S для сохранения").into();
            }
        }
        Ok(msg)
    }
    fn remote(&mut self, id: &str, a: Value) -> DawResult<Value> {
        if self.state.snap.session.transport.fader_pass().is_some()
            && !matches!(
                id,
                "session.status"
                    | "automation.snapshot"
                    | "automation.touch"
                    | "automation.strip_touch"
                    | "automation.plugin_touch"
                    | "automation.insert_touch"
                    | "automation.pass_end"
                    | "transport.play"
                    | "session.regions"
                    | "clip.snapshot"
            )
        {
            return Err(crate::tr("Сначала завершите проход автоматизации").into());
        }
        if self.state.snap.session.transport.exporting()
            && !matches!(
                id,
                "session.status"
                    | "export.cancel"
                    | "console.snapshot"
                    | "music.snapshot"
                    | "session.regions"
            )
        {
            return Err(crate::tr("Идёт экспорт аудио").into());
        }
        if id == "video.edit" {
            self.cut(a["edit"].as_str().ok_or("edit")?)?;
        }
        if matches!(id, "video.snapshot" | "video.edit") {
            return self
                .state
                .film
                .as_deref()
                .cloned()
                .ok_or_else(|| crate::tr("Нет связанного монтажа").into());
        }
        if id == "clip.inbox" {
            return self.imports();
        }
        if id == "session.recent" {
            let rows = startup::recent(startup::output(&self.state.model.file)?)?;
            return Ok(json!({"sessions":rows.iter().map(|r|r.status()).collect::<Vec<_>>() }));
        }
        if id == "session.create" {
            let t = &self.state.snap.session.transport;
            if !t.stopped || t.adjusting || t.exporting() || self.state.punch.is_some() {
                return Err(crate::tr("Остановите транспорт").into());
            }
            let name = a["name"].as_str().ok_or("name")?;
            let file = startup::create(&self.host, startup::output(&self.state.model.file)?, name)?;
            let id = file
                .ancestors()
                .nth(2)
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str());
            return Ok(json!({"name":name,"id":id,"rate":48000}));
        }
        if id == "session.versions" {
            return Ok(
                json!({"active":self.state.active_version(),"names":self.state.versions.as_ref(),"dirty":self.state.snap.session.dirty}),
            );
        }
        if id == "console.presets" {
            return self.preset_list(&a);
        }
        if id == "export.analysis" {
            let report = self
                .report
                .as_ref()
                .filter(|j| j.state == "finished" && j.measurement.is_some())
                .ok_or(crate::tr("Сначала выполните анализ громкости"))?;
            let current = report.measured_revision == Some(self.state.snap.version.revision);
            return Ok(
                json!({"current":current,"report":report,"graph":report.measurement.as_ref().unwrap().graph}),
            );
        }
        if id == "console.snapshot" {
            if self.state.snap.session.transport.adjusting {
                let current = self.engine.music(&self.state.snap.version)?;
                return Ok(
                    json!({"strips":current.console,"room":current.room,"output_db":current.output_db,"output_post":current.output_post,"vcas":current.vcas,"groups":current.groups,"mixes":current.mixes,"markers":current.markers,"effects":self.state.music.effects}),
                );
            }
            return Ok(
                json!({"strips":self.state.music.console,"room":self.state.music.room,"output_db":self.state.music.output_db,"output_post":self.state.music.output_post,"vcas":self.state.music.vcas,"groups":self.state.music.groups,"mixes":self.state.music.mixes,"markers":self.state.music.markers,"effects":self.state.music.effects}),
            );
        }
        if id == "music.source" {
            return Ok(serde_json::to_value(
                self.engine.music_source(&self.state.snap.version, a)?,
            )?);
        }
        if id == "music.midnam" {
            return Ok(self.engine.midnam(&self.state.snap.version, a)?);
        }
        if id == "music.snapshot" {
            return Ok(serde_json::to_value(self.state.music.as_ref())?);
        }
        if id == "review.copy_frame" {
            return Ok(
                json!({"packet": self.state.copy_frame_note(a["id"].as_str().ok_or("id")?)?}),
            );
        }
        if id == "review.preview_frame" {
            let (note, position) = self
                .state
                .preview_frame_note(a["packet"].as_str().ok_or("packet")?)?;
            return Ok(json!({"note":note, "position":position, "token":self.state.note_token()}));
        }
        if id == "review.list" {
            return self
                .state
                .note_list(a["first"].as_u64().ok_or("first")?.try_into()?);
        }
        if matches!(
            id,
            "review.add"
                | "review.frame"
                | "review.take"
                | "review.cue"
                | "review.resolve"
                | "review.paste_frame"
        ) {
            self.execute(Action::Review(a))?;
            let first = if id != "review.resolve" {
                self.state
                    .notes
                    .as_ref()
                    .map_or(0, |d| d.book.notes().len().saturating_sub(1))
            } else {
                0
            };
            return self.state.note_list(first);
        }
        if id == "cue.inbox" {
            return Ok(
                json!({"files":cues::inbox(&self.state.model.file)?.iter().filter_map(|p|p.file_name()?.to_str()).collect::<Vec<_>>()}),
            );
        }
        if id == "cue.list" {
            return Ok(self
                .state
                .cues
                .as_ref()
                .ok_or(crate::tr("Нет субтитров"))?
                .page(
                    a["first"].as_u64().ok_or("first")? as usize,
                    &self.state.snap.version.instance,
                    self.state.snap.session.cue_version,
                ));
        }
        if id == "automation.snapshot" {
            let track = a["track"].as_str().ok_or("track")?;
            let lane = self
                .state
                .shapes
                .lanes
                .get(track)
                .ok_or(crate::tr("Нет автоматизации"))?;
            return Ok(
                json!({"track":track,"curve":lane.curve.as_ref(),"enabled":lane.enabled,"editable":lane.editable}),
            );
        }
        if id == "clip.sources" {
            let first = a["first"].as_u64().ok_or("first")? as usize;
            let all = &self.state.shapes.parents;
            let rows = all.get(first..).unwrap_or_default();
            return Ok(
                json!({"first":first,"total":all.len(),"rows":&rows[..rows.len().min(256)]}),
            );
        }
        if matches!(
            id,
            "clip.fx_list"
                | "clip.inspect"
                | "clip.spectrum"
                | "clip.loudness"
                | "clip.find_silence"
                | "clip.find_onsets"
                | "clip.next_transient"
        ) {
            return Ok(self
                .engine
                .analyze_regions(&self.state.snap.version, id, a)?);
        }
        if id == "clip.snapshot" {
            let id = a["region"].as_str().ok_or("region")?;
            let row = self
                .state
                .regions
                .iter()
                .find(|r| r.id == id)
                .ok_or(crate::tr("Нет региона"))?;
            let shape = self.state.shapes.get(id).ok_or(crate::tr("Нет кривой"))?;
            let mut snapshot = shape.snapshot(row);
            let marks = self.state.model.capture_marks(&shape.sources);
            snapshot["xrun_frames"] = json!(
                marks
                    .frames(row.offset, row.length, row.start)
                    .collect::<Vec<_>>()
            );
            return Ok(snapshot);
        }
        if id == "session.regions" {
            return Ok(Value::Array(self.state.regions.iter().map(|r|json!({"id":r.id,"track":r.track_id,"start":r.start,"length":r.length,"offset":r.offset,"gain":r.gain,"muted":r.muted})).collect()));
        }
        if id != "session.status" {
            if self.state.punch.is_some() {
                return Err(crate::tr("Идёт локальная запись").into());
            }
            let cmd = match id {
                name if name.starts_with("console.") => {
                    let mut edit = a;
                    edit["op"] = json!(name);
                    Action::Console(edit)
                }
                "video.step" => Action::Frame(a["forward"].as_bool().ok_or("forward")?),
                "music.locate" => Action::Locate(a["tick"].as_i64().ok_or("tick")?),
                "music.scene" => Action::Scene(a["row"].as_i64().ok_or("row")? as i32),
                "session.set_end"
                | "session.fit_end"
                | "session.key"
                | "session.timecode"
                | "session.timecode_offset"
                | "session.option"
                | "session.media"
                | "session.take_name"
                | "music.region"
                | "music.transfer"
                | "music.note_mode"
                | "music.crop"
                | "music.trim"
                | "music.rename"
                | "music.delete"
                | "music.flag"
                | "music.split"
                | "music.add"
                | "music.mpe"
                | "music.mpe_quantize"
                | "music.quantize"
                | "music.notes"
                | "music.pattern_store"
                | "music.sequence"
                | "music.change"
                | "music.remove"
                | "music.bus"
                | "music.tempo"
                | "music.meter"
                | "music.cc"
                | "music.expression"
                | "music.tuning"
                | "music.interpolation"
                | "music.program"
                | "music.clock"
                | "transport.record_mode"
                | "transport.auto_input"
                | "transport.monitor"
                | "transport.auto_return"
                | "transport.set_loop"
                | "transport.set_punch"
                | "transport.punch"
                | "arrangement.edit"
                | "location.section"
                | "location.cd"
                | "location.cue"
                | "location.midi_scene"
                | "location.add"
                | "location.cd_text"
                | "location.flag"
                | "location.rename"
                | "location.move"
                | "location.remove" => {
                    let mut edit = a;
                    edit["op"] = json!(id);
                    Action::Music(edit)
                }
                "export.start" => Action::Export(Some(a)),
                "export.loudness" => Action::Export(Some(
                    json!({"format":"analysis","start":a["start"],"end":a["end"]}),
                )),
                "export.midi" | "export.smf" => {
                    let mut plan = a;
                    plan["format"] = json!("midi");
                    Action::Export(Some(plan))
                }
                "export.cancel" => Action::Export(None),
                "automation.strip_prepare" | "automation.strip_pass" | "automation.strip_touch" => {
                    let mut cmd = a;
                    let mixer = id != "automation.strip_touch";
                    if mixer {
                        cmd["mixer"] = json!(true);
                    }
                    cmd["op"] = json!(match id {
                        "automation.strip_prepare" => "automation.prepare",
                        "automation.strip_pass" => "automation.pass_start",
                        _ => "automation.touch",
                    });
                    Action::Control(cmd)
                }
                "automation.insert_prepare"
                | "automation.insert_pass"
                | "automation.insert_touch"
                | "automation.plugin_prepare"
                | "automation.plugin_pass"
                | "automation.plugin_touch" => {
                    let mut cmd = a;
                    cmd["op"] = json!(match id {
                        "automation.plugin_prepare" | "automation.insert_prepare" =>
                            "automation.prepare",
                        "automation.plugin_pass" | "automation.insert_pass" =>
                            "automation.pass_start",
                        _ => "automation.touch",
                    });
                    Action::Control(cmd)
                }
                "automation.prepare"
                | "automation.pass_start"
                | "automation.pass_end"
                | "automation.touch"
                | "transport.shuttle"
                | "transport.preroll"
                | "transport.play_range"
                | "transport.play_from"
                | "transport.loop"
                | "transport.metronome"
                | "transport.panic" => {
                    let mut cmd = a;
                    cmd["op"] = json!(id);
                    Action::Control(cmd)
                }
                "transport.play" => Action::Play(a["playing"].as_bool().ok_or("playing")?),
                "transport.seek" => Action::Seek(a["frame"].as_i64().ok_or("frame")?),
                "clip.import" | "clip.import_midi" | "clip.import_pcm" | "clip.import_bwf" => {
                    Action::Import(self.incoming(
                        &a,
                        id == "clip.import_midi",
                        id == "clip.import_bwf",
                    )?)
                }
                name if name.starts_with("clip.") || name.starts_with("automation.") => {
                    let mut edit = a;
                    edit["op"] = json!(name);
                    Action::Clip(edit)
                }
                "edit.undo" => Action::Undo,
                "edit.redo" => Action::Redo,
                "transport.auto_play" => Action::AutoPlay(a["enabled"].as_bool().ok_or("enabled")?),
                "mixer.mute" => Action::Mute(
                    a["track"].as_str().ok_or("track")?.into(),
                    a["muted"].as_bool().ok_or("muted")?,
                ),
                "mixer.gain" => Action::Gain(
                    a["track"].as_str().ok_or("track")?.into(),
                    a["gain"].as_f64().ok_or("gain")?,
                ),
                "session.branch" => Action::Branch(
                    a["name"].as_str().ok_or("name")?.into(),
                    a["activate"].as_bool().ok_or("activate")?,
                ),
                "session.save" => Action::Save,
                "cue.segment" => Action::CueSegment(
                    a["index"].as_u64().ok_or("index")? as usize,
                    serde_json::from_value(a["action"].clone())?,
                    a["tail_ms"].as_u64().ok_or("tail_ms")? as u32,
                    None,
                ),
                "cue.configure" | "cue.import" | "cue.replace_text" => {
                    Action::Subtitles(cues::Change::read(&self.state.model.file, id, &a)?)
                }
                "cue.go" => Action::Cue(a["index"].as_u64().ok_or("index")? as usize),
                "cue.lead" => Action::Lead(a["ms"].as_u64().ok_or("ms")? as u32),
                "cue.scope" => Action::Scope(
                    a["track"]
                        .as_str()
                        .filter(|s| *s != "project")
                        .unwrap_or("")
                        .into(),
                ),
                "cue.visible" => Action::Visible(a["visible"].as_bool().ok_or("visible")?),
                _ => return Err(crate::tr("Нет такой команды").into()),
            };
            self.execute(cmd)?;
        }
        let s = &self.state.snap.session;
        Ok(
            json!({"revision":self.state.snap.version.revision,"name":s.name,"snapshot":self.state.active_version(),"rate":s.rate,"frame":s.transport.sample,"end":s.end,"tick":s.transport.tick,"analysis":s.transport.analysis,"export":s.transport.export(),"playing":s.transport.rolling,"stopped":s.transport.stopped,"speed":s.transport.analysis.as_ref().map(|a|a.speed),
            "pending_fader":self.state.pending_fader,"follow_regions":s.follow_regions,"adjusting":s.transport.adjusting,"auto_play":s.transport.auto_play,"auto_input":self.state.music.auto_input,"session_monitor":self.state.music.session_monitor,"selected_cue":self.state.cues.as_ref().and_then(|sheet|sheet.selected),"recording":self.state.punch.is_some(),"capturing":s.transport.recording && !s.transport.analysis.as_ref().is_some_and(|a|a.count_in_remaining>0),"xruns":self.xruns,"failed_takes":self.failed_takes,
            "last_capture_plugins": self.last_capture_plugins,
            "last_capture_xruns":self.last_capture_xruns,"capture_xruns_total":self.capture_xruns_total,"backend":"JACK","block_size":s.block_size,"plugins":self.state.ports.plugins,
            "tracks":s.tracks.iter().map(|t|json!({"name":t.name,"id":t.id,"gain":t.gain,"max_gain":t.max_gain,"writable":t.writable,"muted":t.muted,"mute_writable":t.mute_writable})).collect::<Vec<_>>()}),
        )
    }
    fn close(mut self, host: &Path) -> DawResult<()> {
        if self.state.snap.session.transport.fader_pass().is_some() {
            self.finish_fader(false)?;
        }
        if self.state.snap.session.transport.exporting() {
            self.execute(Action::Export(None))?;
        }
        if self.state.punch.is_some() {
            self.finish()?;
        }
        if self.state.snap.session.transport.rolling {
            self.engine.stop()?;
        }
        if self.changed
            || self
                .state
                .music
                .console
                .iter()
                .flat_map(|r| &r.slots)
                .any(|p| p.editor_open)
        {
            self.execute(Action::Save)?;
        }
        self.engine.close()?;
        // From here on only the independent Dummy verifier runs. A
        // timeout must not re-enter the JACK reconnect loop after Close.
        Self::verify_saved(&self.state, &self.options, host).map_err(|e| {
            crate::i18n::message(
                "Не удалось проверить сохранённую копию {} · {e}",
                &[
                    format_args!("{}", self.state.model.file.display()),
                    format_args!("{e}"),
                ],
            )
            .into()
        })
    }
    fn verify_saved(state: &State, options: &CueOptions, host: &Path) -> DawResult<()> {
        let file = &state.model.file;
        let mut checker =
            Engine::verify_with_prefix(host, file, state.music.windows_prefix.as_deref())?;
        let reopened = checker.snapshot()?;
        let (model, rows) = readback(file, &mut checker, &reopened)?;
        if state.snap.session.cue_version != 0 {
            let loaded = cues::Sheet::load(&model.xml, model.rate, &CueOptions::default())?;
            if !state
                .cues
                .as_ref()
                .zip(loaded.as_ref())
                .is_some_and(|(current, other)| current.same_saved(other, options))
            {
                return Err(crate::tr(
                    "Не совпадают реплики или параметры ролей после повторного открытия",
                )
                .into());
            }
        }
        drop(model);
        let s = &state.snap.session;
        let mut after = checker.music(&reopened.version)?;
        let curves = clips::load(&mut checker, &reopened.version)?;
        state.shapes.verify(&curves)?;
        // A playing fader reads a different value at the initial playhead.
        // Its entire absolute curve and Play state have just been compared.
        let automated = |id: &str| {
            curves
                .lanes
                .get(id)
                .is_some_and(|l| l.enabled && !l.curve.points.is_empty())
        };
        for track in &mut after.console {
            if automated(&track.id)
                && let Some(previous) = state.music.console.iter().find(|r| r.id == track.id)
            {
                track.gain = previous.gain;
            }
        }
        if !state.music.same_console(&after) {
            return Err(crate::tr(
                "Не совпадают каналы или порядок вставок после повторного открытия",
            )
            .into());
        }
        if !state.music.same_content(&after) {
            return Err(crate::tr(
                "Не совпадают MIDI, сцены, темп или шины после повторного открытия",
            )
            .into());
        }
        if s.uuid != reopened.session.uuid
            || s.end != reopened.session.end
            || s.transport.auto_play != reopened.session.transport.auto_play
            || s.tracks.len() != reopened.session.tracks.len()
            || rows.len() != state.regions.len()
            || {
                let original: std::collections::HashMap<_, _> =
                    state.regions.iter().map(|r| (&r.id, r)).collect();
                rows.iter().any(|r| original.get(&r.id) != Some(&r))
            }
            || s.tracks.iter().any(|a| {
                !reopened.session.tracks.iter().any(|b| {
                    a.id == b.id
                        && (a.muted == b.muted
                            || after
                                .console
                                .iter()
                                .any(|r| r.id == a.id && r.lane_driven(2)))
                        && (automated(&a.id) || (a.gain - b.gain).abs() < 1e-6)
                })
            })
        {
            return Err(crate::tr("Проверка сохранённой копии не пройдена").into());
        }
        checker.close()?;
        eprintln!(
            "Копия проверена в отдельном процессе libardour · {}",
            file.display()
        );
        Ok(())
    }
}

struct Job {
    film: FilmOptions,
    host: PathBuf,
    source: Source,
    output: PathBuf,
    residual: u32,
    options: CueOptions,
    tx: SyncSender<Event>,
    rx: mpsc::Receiver<Action>,
}
// Keep protocol codes unchanged for scripts. The editor footer should
// explain what prevented an edit and how the user can proceed.
fn edit_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "windows_display" => {
            crate::tr("Проверьте встроенный экран хоста или запустите X11 для системных окон")
        }
        "windows_no_editor" => {
            crate::tr("Плагин не открыл окно. Alt + двойной щелчок откроет регуляторы")
        }
        "windows_index" => crate::tr("Проверьте профиль в меню «Сессия → Плагины и Windows VST»"),
        "media_depth" => crate::tr("Для FLAC доступны только 16 или 24 бита"),
        "invalid_timecode" => crate::tr("Проверьте частоту и смещение тайм-кода"),
        "count_conflict" => {
            crate::tr("Для записи с отступом отключите постоянный отсчёт в свойствах сессии")
        }
        "solo_active" => crate::tr("Сначала отключите солирование и прослушивание каналов"),
        "custom_monitor" => {
            crate::tr("У монитора или мастера есть дополнительные соединения или обработчики")
        }
        "stereo_monitor_required" => crate::tr("Нужна стереосекция мониторинга"),
        "monitor_ports" | "monitor_creation_failed" => {
            crate::tr("Не удалось создать порт мониторинга. Проверьте подключения JACK")
        }
        "import_format" => {
            crate::tr("Для дорожки выберите моно или стерео до 4 часов. Проверьте формат")
        }
        "import_failed" => crate::tr("Не удалось скопировать аудио в папку сессии"),
        "invalid_stage" => crate::tr("Проверьте имя и доступность файла"),
        "punch_enabled" => crate::tr("Перед циклической записью отключите врезку клавишей 8"),
        "punch_position" => crate::tr("Для врезки поставьте головку до включённой границы записи"),
        "recovery_required" => crate::tr(
            "Проверьте журнал восстановления в папке сессии перед следующей записью. Сохраните копию исходных файлов.",
        ),
        "record_restore_failed" => crate::tr(
            "После остановки не удалось вернуть все подключения. Проверьте вход дорожки, мониторинг и выход метронома.",
        ),
        "record_checkpoint_failed" => crate::tr(
            "Запись не началась. Не удалось подготовить аварийный снимок. Проверьте свободное место и права на папку сессии.",
        ),
        "record_journal_failed" => crate::tr(
            "Запись не началась. Не удалось создать журнал восстановления. Проверьте папку сессии и свободное место.",
        ),
        "punch_required" => crate::tr("Выделите фрагмент и нажмите [ для задания врезки"),
        "no_fader_pass" => crate::tr("Сначала начните проход автоматизации"),
        "wrong_fader" => crate::tr("Проход привязан к другому фейдеру"),
        "fader_pass_active" => crate::tr("Сначала завершите проход автоматизации"),
        "linear_playback_required" => {
            crate::tr("Перед перемоткой остановите петлю, диапазон или сцену")
        }
        "invalid_speed" => {
            crate::tr("Выберите скорость от 1/16 до 2 в любом направлении или 0 для остановки")
        }
        "loop_required" => {
            crate::tr("Задайте петлю клавишей ]. Минимальная длина равна блоку аудио")
        }
        "connected_route" => {
            crate::tr("Перед отменой добавления отключите внешние соединения канала")
        }
        "name_in_use" => crate::tr("Имя дорожки уже занято"),
        "strip_limit" => crate::tr("Достигнут предел числа каналов"),
        "route_devices" => crate::tr("Отключите внешние входы и выходы дорожек перед удалением"),
        "route_solo" => {
            crate::tr("Перед удалением отключите соло и изоляцию соло на выбранных дорожках")
        }
        "active_tap" => crate::tr("Перед удалением закройте анализатор RTA для этой дорожки"),
        "duplicate_sidechain" => crate::tr(
            "Выберите дорожки без боковых цепей и внешних посылов. Внутренние посылы на шины поддерживаются",
        ),
        "duplicate_unavailable" => crate::tr("Выберите отдельные дорожки или шины вне групп и VCA"),
        "nonempty_track" => crate::tr("На дорожке остались регионы"),
        "overlap" => crate::tr("Выберите свободное место на MIDI-дорожке"),
        "destination_count" => {
            crate::tr("Для вставки выберите первую из достаточного числа видимых аудиодорожек")
        }
        "empty_clipboard" => crate::tr("Сначала скопируйте аудио в этом окне через Ctrl+C"),
        "empty_mix" => crate::tr("Сцена микшера пуста. Сначала сохраните баланс"),
        "empty_interval" => crate::tr("В выделенном диапазоне нет аудио"),
        "protected_section" => crate::tr(
            "Остановите транспорт и снимите готовность к записи. Монтаж связанных видеосессий отключён",
        ),
        "section_tempo" => crate::tr(
            "Смена темпа или размера внутри проекта пока не поддерживается при перестановке секций",
        ),
        "section_target" => crate::tr("Проверьте позицию вставки и конец сессии"),
        "section_locked" => crate::tr(
            "В зоне монтажа есть защищённый регион, замороженная дорожка, маркер или эффект региона",
        ),
        "section_missing" | "section_open" => {
            crate::tr("Для секции нужны две последовательные границы без блокировки")
        }
        "section_history_changed" => {
            crate::tr("Некоторые объекты изменены, транзакцию нельзя воспроизвести полностью")
        }
        "section_scene" => crate::tr("Секцию с переключением сцены микшера скопировать нельзя"),
        "invalid_scene_link" => crate::tr("Остановите транспорт и выберите вход MIDI для сцен"),
        "invalid_midi_scene" => crate::tr("Сцену MIDI можно назначить на обычную метку позиции"),
        "duplicate_marker" => crate::tr("В этой позиции уже есть метка такого типа"),
        "frozen_track" => crate::tr("Сначала разморозьте дорожку через меню области или дорожки"),
        "protected_track" => {
            crate::tr("Дорожка недоступна для записи. Проверьте защиту, входы и режим наложения")
        }
        "session_range_required" | "locked_range" => {
            crate::tr("Снимите блокировку границ сессии и проверьте положение головки")
        }
        "input_conflict" => {
            crate::tr("На дорожку подан другой сигнал. Проверьте подключения в матрице входов")
        }
        "invalid_track" | "invalid_playlist" => crate::tr("Выберите совместимую аудиодорожку"),
        "empty_curve_buffer" => crate::tr("Скопируйте участок автоматизации"),
        "incompatible_curve" => crate::tr("Выберите такой же параметр с той же привязкой времени"),
        "curve_time" => crate::tr("Проверьте границы автоматизации и конец сессии"),
        "curve_resolution" => crate::tr("Выберите больший интервал между точками"),
        "curve_full" => crate::tr("Слишком много точек автоматизации"),
        "incompatible_bounce" => crate::tr(
            "Для сведения нужна совместимая цепочка. Проверьте число каналов и задержку вставок",
        ),
        "invalid_session_end" => {
            crate::tr("Конец должен быть правее начала. Для подгонки нужен хотя бы один регион")
        }
        "clip_bounds" => crate::tr("Проверьте конец сессии и длину фрагментов. Минимум 64 сэмпла"),
        "locked_region" => {
            crate::tr("Правка недоступна для защищённого региона или замороженной дорожки")
        }
        "shared_playlist" => {
            crate::tr("Один плейлист назначен нескольким дорожкам. Сделайте отдельную копию")
        }
        "normalization_gain" => {
            crate::tr("Требуется усиление выше предела ×16. Уменьшите цель нормализации")
        }
        "protected_group" => crate::tr("Защищённая группа или идёт запись"),
        "protected_group_gain" | "protected_group_control" => {
            crate::tr("Один из участников группы защищён или читает автоматизацию")
        }
        "invalid_group_name" => crate::tr("Задайте уникальное имя группы длиной до 128 байт"),
        "group_conflict" => crate::tr("Дорожка занята другой группой или закреплена"),
        "unknown_group" => crate::tr("Группа не найдена"),
        "export_busy" => crate::tr("Сначала завершите экспорт"),
        "export_destination" => crate::tr("Не удалось создать папку экспорта в рабочей копии"),
        "export_space" => crate::tr("Недостаточно места для экспорта"),
        "export_routes" => crate::tr("Выберите до 32 разных полос с аудиовыходом"),
        "export_range" => crate::tr("Отрезок должен находиться в границах записи"),
        "export_format" => crate::tr("Проверьте формат, разрядность и дизеринг"),
        "export_name" => crate::tr("Введите имя без разделителей пути, не более 96 байт"),
        "export_too_long" => crate::tr("Слишком большой файл. Выберите W64 или CAF"),
        "analysis_timeout" => {
            crate::tr("Анализ остановлен без изменений. Попробуйте уменьшить выделение")
        }
        "analysis_limit" => {
            crate::tr("Сократите выделение до восьми результатов и 300 канало-секунд")
        }
        "analysis_channels" => crate::tr("Анализ громкости доступен для моно и стерео"),
        "analysis_failed" => crate::tr(
            "Не удалось измерить уровень. Проверьте исходники или отключите дополнительные ограничения",
        ),
        "region_limit" => crate::tr("Достигнут лимит регионов в редакторе"),
        "stale_properties" => crate::tr("Сессия изменена. Откройте свойства области снова"),
        "stale_onsets" => crate::tr("Сессия изменилась. Выполните поиск атак ещё раз"),
        "stale_silence" => crate::tr("Сессия изменилась. Выполните поиск тишины ещё раз"),
        "no_edge" => crate::tr("Выделите участок с краем хотя бы одной области"),
        "stretch_bounds" => {
            crate::tr("Задайте длительность от 25 до 400% и проверьте суммарное растяжение")
        }
        "pitch_bounds" => crate::tr("Высоту можно менять в пределах двух октав"),
        "render_failed" | "short_render" | "render_duration" => {
            crate::tr("Не удалось создать полный аудиофайл. Исходные регионы сохранены")
        }
        "storage" => crate::tr("Недостаточно места для обработанного звука"),
        "source_bounds" => crate::tr("Не хватает звука в исходном файле для продления области"),
        "fade_bounds" => crate::tr("Проверьте длину фейда и границы области"),
        "fades_disabled" => crate::tr("В сессии отключены фейды регионов"),
        "curve_anchor" => crate::tr("Крайние точки можно перемещать только по уровню"),
        "inactive_curve" => crate::tr("Включите воспроизведение автоматизации"),
        "duplicate_send" => crate::tr("На эту шину уже есть посыл"),
        "invalid_bus" => crate::tr("Для посыла нужна отдельная аудиошина"),
        "pin_memory_shape" => {
            crate::tr("Схема не подходит. Проверьте ширину полосы и входы боковой цепи")
        }
        "pin_memory_occupied" => crate::tr("Ячейка занята. Для замены удерживайте Shift"),
        "pin_memory_empty" => crate::tr("Сначала сохраните схему в эту ячейку"),
        "bundle_changed" => {
            crate::tr("Не удалось вернуть все связи группы. Нажмите F5 и проверьте матрицу")
        }
        "port_unavailable" => crate::tr("Порт недоступен. Нажмите F5 и проверьте всю группу"),
        "disarm_filter" => crate::tr("Перед сменой каналов MIDI снимите готовность к записи"),
        "release_keys" => crate::tr("Сначала отпустите все клавиши MIDI"),
        "midi_replace_only" => crate::tr("Для замены выберите одну MIDI-дорожку без петли"),
        "stale_note_mode" => crate::tr("Режим нот изменился. Проверьте текущее состояние дорожки"),
        "invalid_note_mode" => crate::tr("Выберите обычные или ударные ноты"),
        "stale_midi_bounds" => crate::tr("Границы MIDI изменились. Обновите просмотр источника"),
        "unsupported_midi_source" => {
            crate::tr("Для просмотра исходных нот нужна новая версия движка")
        }
        "protected_clip" => crate::tr("В области правки есть защищённый MIDI-регион"),
        "take_conflict" => crate::tr("Плейлист изменился. Отмена дубля остановлена"),
        "protected_take" => crate::tr("Остановите запись и выберите исходный плейлист"),
        "unsupported_midi_event" => {
            crate::tr("Для этих событий MIDI требуется новая версия движка")
        }
        "invalid_mpe" => crate::tr("Выберите нижнюю или верхнюю зону MPE"),
        "mpe_interpolation" => {
            crate::tr("У кривых разная интерполяция. Выберите свободный канал MPE")
        }
        "mpe_master" => crate::tr("На общем канале зоны MPE нельзя править отдельный голос"),
        "mpe_polyphony" => {
            crate::tr("Для MPE нужен отдельный канал для каждой одновременно звучащей ноты")
        }
        "mpe_occupied" => crate::tr("В этом месте канал MPE занят другой нотой или её событиями"),
        "mpe_resolution" => crate::tr("Две точки MPE попадут в один тик. Увеличьте длину ноты"),
        "note_conflict" | "ambiguous_note" => {
            crate::tr("Исходная нота изменилась. Выберите её заново")
        }
        "tuning_conflict" => crate::tr("Таблица строя изменилась или сохранена в другом формате"),
        "invalid_tuning" => crate::tr("Проверьте ступени SCL и назначение опорной клавиши в KBM"),
        "missing_tuning" => crate::tr("Файл строя недоступен в папке Import этого проекта"),
        "pattern_conflict" => crate::tr("Паттерн изменился или сохранён в другом формате"),
        "missing_fluidsynth" => crate::tr("Эта сборка движка не поддерживает ACE Fluid Synth"),
        "soundfont_missing" => crate::tr(
            "Нет банка SoundFont. Выберите другой SF2 в меню инструмента перед сохранением или экспортом",
        ),
        "invalid_soundfont" => crate::tr("Выберите обычный файл SF2 до 512 МиБ в папке Import"),
        "soundfont_copy" => crate::tr("Не удалось создать копию банка в каталоге инструмента"),
        "soundfont_duplicate" => {
            crate::tr("Для второй копии создайте MIDI-дорожку и назначьте ей банк SF2 отдельно")
        }
        "soundfont_state" => crate::tr("В проекте нет сохранённого банка ACE Fluid Synth"),
        "soundfont_load" => crate::tr("ACE Fluid Synth не удалось загрузить банк SF2"),
        "invalid_pattern" => crate::tr("Проверьте параметры ряда и длину раздела"),
        "empty_pattern" => crate::tr("В разделе нет шагов с нотами"),
        "pattern_tail" => crate::tr("Конец раздела обрезает ноту. Увеличьте длину раздела"),
        "pattern_limit" => crate::tr("За одну операцию можно вставить до 1024 нот"),
        "note_overlap" => crate::tr("Перекрытие нот одной высоты и канала"),
        "outside_clip" => crate::tr("Ноты выходят за границу MIDI-региона"),
        "release_velocity" => crate::tr("Сохраните исходную скорость отпускания ноты"),
        "invalid_expression" => crate::tr("Проверьте вид события MIDI, канал и номер ноты"),
        "bank_requires_program" => {
            crate::tr("Укажите банк и программу вместе в выборе программы MIDI")
        }
        "midi_lane" => {
            crate::tr("Выберите полосу с событиями непрерывного контроллера или давления")
        }
        "midi_lane_changed" => {
            crate::tr("Способ воспроизведения уже изменился. Проверьте полосу и повторите выбор")
        }
        "ambiguous_program" | "ambiguous_cc" => {
            crate::tr("В этой точке несколько событий. Выберите другую позицию")
        }
        "invalid_midi_chase" => crate::tr("Для возобновления нот выберите MIDI-дорожку"),
        "invalid_midi_filter" => {
            crate::tr("Выберите каналы MIDI-дорожки. Для перевода нужен один канал")
        }
        "strict_wiring" => crate::tr(
            "Для смены режима нужны автоматические моно- или стереовставки без боковых цепей и стереовыход полосы",
        ),
        "output_fixed" => {
            crate::tr("Число выходов задано режимом полосы или последним процессором")
        }
        "output_busy" => crate::tr(
            "На последнем выходе есть связь или сохранённое назначение. Сначала отключите его",
        ),
        "io_fx_connected" => {
            crate::tr("Сначала отсоедините источник или приёмник эффекта в меню входа или выхода")
        }
        "insert_protected" => crate::tr(
            "Сначала отключите внешнюю вставку и её связи. Для дублирования удалите вставку",
        ),
        "insert_connected" => {
            crate::tr("Сначала выключите внешнюю вставку и отсоедините обе стороны")
        }
        "insert_wiring" => crate::tr(
            "Выключите вставку. Проверьте посыл и возврат каждого канала, снимите готовность к записи",
        ),
        "insert_measure" => crate::tr(
            "Нет устойчивого возврата. Проверьте первый канал и полярность. Прежняя задержка сохранена",
        ),
        "insert_realtime" => {
            crate::tr("Запишите живой возврат и выключите внешнюю вставку перед экспортом")
        }
        "send_connected" => crate::tr("Перед удалением отсоедините выходы посыла в меню JACK"),
        "duplicate_key" => crate::tr("С этой полосы уже есть посыл на выбранный вход"),
        "occupied_sidechain" => crate::tr("Для посыла выберите свободный вход боковой цепи"),
        "patch_conflict" => crate::tr(
            "Старая связь изменилась или новая уже есть. Обновите матрицу и повторите выбор",
        ),
        "bank_width" => crate::tr(
            "Для всей группы не хватает каналов. Выберите первый канал или уменьшите группу",
        ),
        "feedback_loop" => crate::tr("Это соединение создаст петлю обратной связи"),
        "invalid_port" | "patch_failed" => crate::tr("Проверьте канал и обновите список портов"),
        "unsupported_pin_map" => {
            crate::tr("Для этой операции с портами или инструментом обновите хост Radour")
        }
        "instrument_wiring" => crate::tr(
            "Отключите выходы 3–16 и проверьте вставки, посылы и режим ввода-вывода после инструмента",
        ),
        "pin_conflict" => crate::tr("Выход уже занят другим пином или сквозным MIDI"),
        "incompatible_pins" => {
            crate::tr("Несовместимые входы или выходы. Выберите другое место в цепочке")
        }
        "plugin_channels" => crate::tr("Для этой области нужен эффект с другим числом каналов"),
        "unsupported_plugin" | "missing_plugin" => {
            crate::tr("Эффект отсутствует в проверенном каталоге")
        }
        "protected_sidechain" => crate::tr(
            "Отключите источник или сохранённый порт. Перед отключением боковой цепи уберите дополнительные входы",
        ),
        "unknown_target" | "unknown_effect" => {
            crate::tr("Цепочка изменилась. Выберите вставку заново")
        }
        "snapshot_exists" => {
            crate::tr("Снимок с таким именем уже существует или имя занято другим файлом")
        }
        "invalid_name" | "protected_name" => {
            crate::tr("Проверьте имя и доступность переименования")
        }
        _ => return None,
    })
}

impl Job {
    fn work(&self) -> DawResult<()> {
        let mut file = match &self.source {
            Source::Existing(source) => {
                if source.with_file_name(recovery::JOURNAL).exists() {
                    return Err(crate::tr("Есть незавершённая запись. Сначала проверьте журнал .dawlab-recording.json и файлы восстановления в копии").into());
                }
                copy_session(source, &self.output)?
            }
            Source::Empty(name) => startup::create(&self.host, &self.output, name)?,
        };
        eprintln!("Рабочая копия · {}", file.display());
        self.tx
            .send(Event::Copy(file.clone()))
            .map_err(|_| crate::tr("Окно закрыто"))?;
        loop {
            let problem = match self.connected(&mut file) {
                Ok(()) => return Ok(()),
                Err(err) => err,
            };
            let lost = matches!(
                problem.downcast_ref::<engine::Error>(),
                Some(engine::Error::Closed | engine::Error::Timeout)
            ) || matches!(problem.downcast_ref::<engine::Error>(),Some(engine::Error::Rejected{code,..}) if matches!(code.as_str(),"device_lost"|"no_output"|"jack"|"output_connect"));
            if !lost {
                return Err(problem);
            }
            let message=match recovery::salvage(&file)?{
                Some(path)=>crate::i18n::message("JACK отключён. Проверьте незавершённый дубль в {}", &[format_args!("{}",path.display())]),
                None=>crate::tr("Нет соединения с JACK. При повторном подключении откроется последняя сохранённая копия").into(),
            };
            eprintln!("{message}");
            self.tx
                .send(Event::Offline(message))
                .map_err(|_| crate::tr("Окно закрыто"))?;
            loop {
                match self.rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(Action::Restart) => break,
                    Ok(Action::Close) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                    Ok(Action::Remote((_, _, reply))) => {
                        let _ = reply.send(Err(crate::tr("Нет соединения с JACK").into()));
                    }
                    _ => (),
                }
            }
        }
    }
    fn connected(&self, file: &mut PathBuf) -> DawResult<()> {
        let mut d = Desk::open(&self.host, file, self.residual, &self.options)?;
        d.bind(&self.film)?;
        d.publish(&self.tx)?;
        let hint = if d.state.film.is_some() {
            crate::tr(
                "F7 — монитор   ·   Shift + ← → — кадр   ·   Alt + Shift + S — разрез   ·   Монтаж сохраняется в копии",
            )
        } else if d.state.music.clips.is_empty() {
            crate::tr("Вход подключается только во время записи. Используйте наушники")
        } else {
            crate::tr(
                "Пробел — пуск и стоп    ·    Home — начало    ·    Связанные повторы редактируются вместе",
            )
        };
        self.tx.send(Event::Done(hint.into())).ok();
        let mut observer: Vec<(String, String, bool)> = Vec::new();
        let mut momentary = false;
        let mut last_meter = std::time::Instant::now();
        loop {
            if d.state.model.file != *file {
                file.clone_from(&d.state.model.file);
            }
            let exporting = d.state.snap.session.transport.exporting();
            let time = if exporting {
                75
            } else if d.state.punch.is_some()
                || d.state.snap.session.transport.rolling
                || observer.iter().any(|(_, _, graphs)| *graphs)
            {
                33
            } else {
                150
            };
            let mut remote = None;
            let interval = Duration::from_millis(time);
            match self
                .rx
                .recv_timeout(interval.saturating_sub(last_meter.elapsed()))
            {
                Ok(Action::Observe(target)) => observer = target,
                Ok(Action::Displays(revision, visible)) => {
                    let v = &d.state.snap.version;
                    let pictures = if v.revision == revision
                        && !exporting
                        && d.state.punch.is_none()
                        && d.state.midi_take.is_none()
                    {
                        d.engine
                            .console_inline(v, &visible)
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|(id, (seq, bytes))| {
                                Some((id, seq, decode_tile(&bytes)?, bytes.len()))
                            })
                            .collect()
                    } else {
                        vec![]
                    };
                    self.tx.send(Event::Displays(revision, pictures)).ok();
                    if last_meter.elapsed() < interval {
                        continue;
                    }
                }
                Ok(Action::MeterOptions(policy)) => {
                    let applied = matches!(d.engine.meter_preferences(policy), Ok(true));
                    self.tx.send(Event::MeterOptions(applied)).ok();
                }
                Ok(Action::PianoKey(note)) => {
                    let msg = match d.engine.piano_audition(&d.state.snap.version, note) {
                        Ok(true) => continue,
                        Ok(false) => crate::tr("Этот канал отключён фильтром воспроизведения"),
                        Err(engine::Error::Rejected { code, .. })
                            if code == "unsupported_note_mode" =>
                        {
                            crate::tr("Обновите движок для прослушивания нот")
                        }
                        Err(_) => crate::tr(
                            "Проверьте дорожку и остановите транспорт перед прослушиванием",
                        ),
                    };
                    self.tx.send(Event::PianoKeyError(msg)).ok();
                }
                Ok(Action::Keyboard(events)) => {
                    if !matches!(d.engine.musical_keys(json!(events)), Ok(true)) {
                        self.tx.send(Event::KeyError).ok();
                    }
                }
                Ok(Action::Midnam(token, query)) => {
                    let result = d
                        .engine
                        .midnam(&d.state.snap.version, query)
                        .unwrap_or(Value::Null);
                    self.tx.send(Event::Midnam(token, result)).ok();
                }
                Ok(Action::Trace(token, plan)) => {
                    let response = d
                        .engine
                        .midi_journal(plan)
                        .unwrap_or_else(|_| json!({"lost":true}));
                    self.tx.send(Event::Trace(token, response)).ok();
                }
                Ok(Action::InputLevels(reset)) => {
                    let levels = d.engine.recorder_levels(reset).unwrap_or_default();
                    self.tx.send(Event::Inputs(levels)).ok();
                }
                Ok(Action::Response(token, plan)) => {
                    let result = d.engine.plugin_response(plan).unwrap_or(Value::Null);
                    self.tx.send(Event::Response(token, result)).ok();
                }
                Ok(Action::Load(plan)) => {
                    let response = d
                        .engine
                        .plugin_load(plan)
                        .unwrap_or_else(|_| json!({"error":true}));
                    self.tx.send(Event::Load(response)).ok();
                }
                Ok(Action::FxWave(task)) => {
                    let reply = task.run(&mut d.engine, &d.state);
                    self.tx.send(Event::FxWave(reply)).ok();
                }
                Ok(Action::Spectrum(plan)) => {
                    let token = plan["token"].as_u64().unwrap_or_default();
                    if !matches!(d.engine.spectrum(plan), Ok(true)) {
                        let _ = d.engine.spectrum(Value::Null);
                        self.tx.send(Event::SpectrumError(token)).ok();
                    }
                }
                Ok(Action::Remote(mut request)) if request.0.starts_with("workspace.") => {
                    // Resolve Region FX on the owner, never block GPUI on an engine call.
                    if request.0 == "workspace.region_line" && request.1["slot"] != "" {
                        match d.remote("clip.fx_list", json!({"region":request.1["region"]})) {
                            Ok(data) => request.1["_live_chain"] = data,
                            Err(e) => {
                                let _ = request.2.send(Err(e.to_string()));
                                continue;
                            }
                        }
                    }
                    self.tx
                        .send(Event::Workspace(request))
                        .map_err(|_| crate::tr("Окно закрыто"))?;
                    if last_meter.elapsed() < interval {
                        continue;
                    }
                }
                Ok(Action::Remote(request)) => remote = Some(request),
                Ok(Action::Close) if exporting => break,
                Ok(cmd) if exporting && !matches!(cmd, Action::Export(None)) => {
                    self.tx
                        .send(Event::Done(crate::tr("Идёт экспорт аудио").into()))
                        .ok();
                }
                Ok(Action::Sample(pending)) => {
                    let sample = pending.lock().unwrap().take();
                    let version = &d.state.snap.version;
                    if let Some((revision, edit)) = sample
                        && revision == version.revision
                        && d.state.punch.is_none()
                    {
                        if edit["op"] == "automation.touch" {
                            if d.state.snap.session.transport.fader_pass().is_some() {
                                match d.engine.control(version, edit) {
                                    Ok(_) | Err(engine::Error::Rejected { .. }) => (),
                                    Err(e) => return Err(e.into()),
                                }
                            }
                            if last_meter.elapsed() < interval {
                                continue;
                            }
                        } else if d.state.snap.session.transport.fader_pass().is_none() {
                            let pressing = edit["op"] == "console.switch";
                            let refresh = pressing || momentary;
                            momentary = pressing;
                            match d.engine.console_preview(version, edit) {
                                Ok(_) if refresh => {
                                    // Only publish temporary lights to the window. Keep
                                    // the committed mixer for cancellation and saving.
                                    let original = d.state.music.clone();
                                    d.state.music = Arc::new(d.engine.music(version)?);
                                    d.publish(&self.tx)?;
                                    d.state.music = original;
                                }
                                Ok(_) | Err(engine::Error::Rejected { .. }) => (),
                                Err(e) => return Err(e.into()),
                            }
                        }
                    }
                }
                Ok(Action::Close) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(ref cmd)
                    if d.state.snap.session.transport.fader_pass().is_some()
                        && !matches!(cmd, Action::Stop | Action::Play(false))
                        && !matches!(cmd,Action::Control(a) if a["op"]=="automation.touch" || a["op"]=="automation.pass_end") =>
                {
                    self.tx
                        .send(Event::Done(
                            crate::tr("Завершите запись автоматизации пробелом").into(),
                        ))
                        .ok();
                }
                Ok(cmd)
                    if d.state.punch.is_some()
                        && !matches!(cmd, Action::Stop | Action::AbortCapture) =>
                {
                    self.tx
                        .send(Event::Done(crate::tr("Идёт запись").into()))
                        .ok();
                }
                Ok(cmd) => {
                    let recording = d.state.punch.is_some();
                    let cmd = if let Action::Release(revision, edit) = cmd {
                        if d.state.snap.version.revision != revision {
                            self.tx
                                .send(Event::Done(
                                    crate::tr("Микшер изменился во время жеста").into(),
                                ))
                                .ok();
                            continue;
                        }
                        Action::Console(edit)
                    } else {
                        cmd
                    };
                    let preset = match &cmd {
                        Action::Console(a) if a["op"] == "console.preset" => Some(a.clone()),
                        _ => None,
                    };
                    let cue = matches!(
                        cmd,
                        Action::Import(_)
                            | Action::Control(_)
                            | Action::Branch(_, _)
                            | Action::Export(_)
                            | Action::Film(_)
                            | Action::Frame(_)
                            | Action::Locate(_)
                            | Action::Seek(_)
                            | Action::Transient(_)
                            | Action::Cue(_)
                            | Action::Review(_)
                            | Action::Subtitles(_)
                            | Action::CueSegment(..)
                            | Action::Lead(_)
                            | Action::Scope(_)
                            | Action::Step(_)
                            | Action::Visible(_)
                    );
                    // Only an acknowledged local Stop may unlock one deferred cue.
                    // Disconnects, cancellation, short writes and XRUNs keep their warning.
                    let stopping = recording && matches!(cmd, Action::Stop);
                    let result = d.execute(cmd);
                    let saved = stopping && result.is_ok() && d.last_capture_xruns == 0;
                    let msg = match capture_notice(result) {
                        Ok(msg) => {
                            if let Some(edit)=preset {self.tx.send(Event::Preset(edit)).map_err(|_|crate::tr("Окно закрыто"))?;}
                            msg
                        },
                        Err(engine_error) if engine_error.downcast_ref::<engine::Error>().is_some_and(|e|
                            matches!(e,engine::Error::Rejected{code,..} if code == "stop_first")) && !recording => {
                            crate::tr("Сначала остановите воспроизведение пробелом").into()
                        }
                        Err(e) if !recording && matches!(e.downcast_ref::<engine::Error>(),
                            Some(engine::Error::Rejected{code,..}) if code=="bank_changed") => {
                            d.state.ports = d.engine.live_ports()?;
                            d.state.music = Arc::new(d.engine.music(&d.state.snap.version)?);
                            crate::tr("Входы изменились. Проверьте подключения и выберите группу заново").into()
                        }
                        Err(e) if !recording && matches!(e.downcast_ref::<engine::Error>(),
                            Some(engine::Error::Rejected{code,..}) if matches!(code.as_str(),"no_output"|"no_input"|"output_connect")) => {
                            d.state.ports = d.engine.live_ports()?;
                            crate::tr("Проверьте соединения JACK и выберите доступные вход и выход").into()
                        }
                        Err(e) if (cue || preset.is_some()) && e.downcast_ref::<engine::Error>().is_none() => {
                            e.to_string()
                        }
                        Err(err) if !recording && d.state.punch.is_none() => {
                            match err.downcast_ref::<engine::Error>() {
                                Some(engine::Error::Rejected { code, .. }) => edit_hint(code)
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| err.to_string()),
                                _ => return Err(err),
                            }
                        }
                        Err(err) => return Err(err),
                    };
                    d.publish(&self.tx)?;
                    self.tx
                        .send(if saved {
                            Event::TakeSaved(msg)
                        } else {
                            Event::Done(msg)
                        })
                        .map_err(|_| crate::tr("Окно закрыто"))?;
                }
                Err(RecvTimeoutError::Timeout) => (),
            }
            let status = if !exporting && d.state.punch.is_none() {
                d.engine.editor_streams(&observer)
            } else {
                d.engine.live_status()
            };
            let mut levels = match status {
                Ok(pair) => pair,
                Err(engine::Error::Rejected { code, .. })
                    if code == "input_lost" && d.state.punch.is_some() =>
                {
                    let saved = capture_notice(d.finish())?;
                    d.publish(&self.tx)?;
                    self.tx
                        .send(Event::Done(crate::i18n::message(
                            "Вход отключён. {saved}. Проверьте конец записи",
                            &[format_args!("{saved}")],
                        )))
                        .ok();
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if levels.windows_changed {
                d.state.music = Arc::new(d.engine.music(&d.state.snap.version)?);
                d.changed = true;
                d.state.snap.session.dirty = true;
                d.publish(&self.tx)?;
            }
            // A plugin can report latency asynchronously, after our edit
            // was acknowledged. Preserve the cached parameters and history.
            let delay = &levels.insert_latency;
            if !delay.is_empty()
                && d.state
                    .music
                    .console
                    .iter()
                    .flat_map(|r| &r.slots)
                    .any(|s| delay.get(&s.id).is_some_and(|&n| n != s.latency))
            {
                for r in &mut Arc::make_mut(&mut d.state.music).console {
                    for s in &mut r.slots {
                        if let Some(&n) = delay.get(&s.id) {
                            s.latency = n;
                        }
                    }
                }
                d.publish(&self.tx)?;
            }
            let meter = &mut levels.transport;
            d.xruns = meter.xruns;
            let punching = d.state.music.punch_in || d.state.music.punch_out;
            if meter.fader_pass().is_some() && meter.stopped && !meter.rolling {
                let saved = d.finish_fader(false)?;
                d.publish(&self.tx)?;
                self.tx.send(Event::Done(saved)).ok();
                if let Some((id, a, reply)) = remote {
                    let result = if matches!(id.as_str(), "session.status" | "automation.snapshot")
                    {
                        d.remote(&id, a).map_err(|e| e.to_string())
                    } else {
                        Err(crate::tr("Транспорт уже завершил проход").to_owned())
                    };
                    let _ = reply.send(result);
                }
                continue;
            }
            if d.state.punch.is_some() && !meter.recording && !(punching && meter.rolling) {
                let saved = capture_notice(d.finish())?;
                d.publish(&self.tx)?;
                self.tx
                    .send(Event::Done(crate::i18n::message(
                        "Запись прервана. {saved}",
                        &[format_args!("{saved}")],
                    )))
                    .ok();
                continue;
            }
            d.advance_export(false);
            if let Some(a) = meter.analysis.as_mut() {
                a.export = d.report.clone();
            }
            if exporting && !meter.exporting() {
                let msg = match meter.export() {
                    Some(job) if job.format == "analysis" => match job.state.as_str() {
                        "finished" => crate::tr("Громкость мастера измерена").into(),
                        "cancelled" => crate::tr("Анализ отменён").into(),
                        _ => crate::tr("Не удалось измерить громкость").into(),
                    },
                    Some(job) if job.state == "finished" => crate::i18n::message(
                        "Экспорт завершён   ·   export/{}   ·   файлов {}",
                        &[
                            format_args!("{}", job.folder.as_deref().unwrap_or("")),
                            format_args!("{}", job.files.len()),
                        ],
                    ),
                    Some(job) if job.state == "cancelled" => crate::tr("Экспорт отменён").into(),
                    _ => crate::tr(
                        "Не удалось завершить экспорт. Проверьте формат и свободное место",
                    )
                    .into(),
                };
                self.tx.send(Event::Done(msg)).ok();
            }
            d.state.snap.session.transport = meter.clone();
            last_meter = std::time::Instant::now();
            let _ = self.tx.try_send(Event::Meter(levels, last_meter));
            if let Some((id, a, reply)) = remote {
                let preset = (id == "console.preset").then(|| a.clone());
                let result = d.remote(&id, a).map_err(|e| e.to_string());
                if result.is_ok()
                    && let Some(edit) = preset
                {
                    self.tx
                        .send(Event::Preset(edit))
                        .map_err(|_| crate::tr("Окно закрыто"))?;
                }
                let changed = result.is_ok()
                    && id != "session.status"
                    && !matches!(
                        id.as_str(),
                        "session.recent" | "session.create" | "session.versions"
                    )
                    && id != "session.regions"
                    && id != "clip.snapshot"
                    && id != "clip.inbox"
                    && id != "clip.sources"
                    && !matches!(
                        id.as_str(),
                        "clip.fx_list"
                            | "clip.inspect"
                            | "clip.spectrum"
                            | "clip.loudness"
                            | "clip.find_silence"
                            | "clip.find_onsets"
                            | "clip.next_transient"
                    )
                    && id != "automation.snapshot"
                    && id != "cue.inbox"
                    && id != "cue.list"
                    && id != "video.snapshot"
                    && id != "console.presets"
                    && id != "export.analysis"
                    && id != "console.snapshot"
                    && id != "music.source"
                    && id != "music.midnam"
                    && id != "music.snapshot";
                let _ = reply.send(result);
                if changed {
                    d.publish(&self.tx)?;
                }
            }
        }
        d.close(&self.host)
    }
}
pub(crate) fn run(
    source: Source,
    output: PathBuf,
    residual: u32,
    ctrl: Option<Option<String>>,
    options: CueOptions,
    film: FilmOptions,
) -> DawResult<()> {
    let host = take::host()?;
    if !output.is_dir() {
        return Err(crate::tr("Нет каталога для копий").into());
    }
    let (tx, events) = mpsc::sync_channel(8);
    // A single outstanding request from each producer. Lua/MCP wakes the
    // owner just like a click, independently of the meter refresh interval.
    // One slot each for local actions, the coalesced preview and Lua/MCP.
    let (commands, rx) = mpsc::sync_channel(3);
    let commands = Arc::new(commands);
    if let Some(mode) = ctrl {
        // A blocked stdin reader must not keep the session alive after window exit.
        let weak = Arc::downgrade(&commands);
        control::start_dispatch(daw_control::Surface::Live, mode, move |request| {
            weak.upgrade()
                .is_some_and(|tx| tx.send(Action::Remote(request)).is_ok())
        });
    }
    let studio = view::host::prepare();
    let montage = film.link;
    let movie = if montage { None } else { film.movie.clone() };
    let job = Job {
        film,
        host,
        options,
        source,
        output,
        residual,
        tx,
        rx,
    };
    let owner = std::thread::Builder::new()
        .name("live-owner".into())
        .spawn(move || {
            let event = match job.work() {
                Ok(()) => Event::Verified,
                Err(e) => {
                    eprintln!("Граф JACK · {e}");
                    Event::Failed(e.to_string())
                }
            };
            let _ = job.tx.send(event);
        })?;
    view::run(commands, events, residual, movie, montage, studio);
    owner
        .join()
        .map_err(|_| crate::tr("Сбой потока управления"))?;
    Ok(())
}
