// SPDX-License-Identifier: GPL-3.0-or-later
//! Synchronous client for tools/lab/engine. Keep one Engine on a worker thread.
//! Never call this API in the audio callback or on the GPUI event loop.
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const MARKER: &str = ".dawlab-copy-v1";
const MAX_REPLY: u64 = 4 * 1024 * 1024;
const OPS: &[&str] = &[
    "session.open",
    "session.snapshot",
    "transport.status",
    "transport.seek",
    "transport.play",
    "transport.stop",
    "mixer.gain",
    "mixer.undo",
    "mixer.redo",
    "session.save",
    "session.close",
];

/// Materialize a closed, trusted session in a new private directory inside an existing parent.
/// The returned .ardour path persists after close. Neither links nor recovery files are imported.
pub fn copy_session(source: &Path, parent: &Path) -> io::Result<PathBuf> {
    fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let src = entry.path();
            let dst = to.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                copy_tree(&src, &dst)?;
            } else if !kind.is_file()
                || matches!(
                    src.extension().and_then(|e| e.to_str()),
                    Some("pending" | "reclog")
                )
            {
                return Err(io::Error::other(
                    "linked, special or recovery file in session",
                ));
            } else if entry.file_name() != MARKER {
                fs::copy(src, dst)?;
            }
        }
        Ok(())
    }

    if !source.symlink_metadata()?.is_file() || source.extension().is_none_or(|e| e != "ardour") {
        return Err(io::Error::other("expected a regular .ardour file"));
    }
    let source = source.canonicalize()?;
    let dir = source.parent().unwrap();
    // A copy in use by another adapter may be between snapshot and history writes.
    #[cfg(target_os = "linux")]
    let _source_lock = {
        let handle = fs::File::open(dir)?;
        handle.try_lock_shared()?;
        handle
    };
    if !dir.join("interchange").is_dir() {
        return Err(io::Error::other(
            "expected a self-contained session directory",
        ));
    }
    let parent = parent.canonicalize()?;
    let file = source
        .file_name()
        .unwrap()
        .to_str()
        .filter(|s| !s.contains(['\n', '\r']) && *s != ".ardour")
        .ok_or_else(|| io::Error::other("invalid snapshot name"))?;
    if parent.starts_with(dir) {
        return Err(io::Error::other("destination inside source session"));
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Protect copied recordings from the moment the directory is created,
        // even under a shared parent with a permissive process umask.
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let tmp = builder.prefix("dawlab-").tempdir_in(parent)?;
    let dest = tmp.path().join(dir.file_name().unwrap());
    copy_tree(dir, &dest)?;
    fs::write(dest.join(MARKER), file)?;
    let _ = tmp.keep();
    Ok(dest.join(file))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Version {
    /// Unique to this activation, even on reopening the same Ardour UUID.
    pub instance: String,
    pub revision: u64,
}

#[derive(Debug, Deserialize)]
pub struct Hello {
    pub minor: u32,
    pub pid: u32,
    pub build: String,
    pub backend: String,
    pub unit: String,
    pub ops: Vec<String>,
    #[serde(default)]
    pub max_request: Option<usize>,
    /// Optional positional encoding of region properties. Unknown and
    /// absent versions use the named fields supported by older hosts.
    #[serde(default)]
    pub shape_rows: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub audio: bool,
    /// Linear coefficient, 1.0 is unity.
    pub gain: f64,
    pub max_gain: f64,
    pub writable: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub mute_writable: bool,
}

#[derive(Debug, Deserialize, PartialEq)]
pub struct AudioRegion {
    pub track_id: String,
    pub id: String,
    pub start: i64,
    pub offset: i64,
    pub length: i64,
    pub gain: f32,
    pub muted: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Transport {
    #[serde(default)]
    pub adjusting: bool,
    #[serde(default)]
    pub analysis: Option<Box<Analysis>>,
    #[serde(default)]
    pub tick: i64,
    pub sample: i64,
    pub rolling: bool,
    pub stopped: bool,
    pub auto_play: bool,
    /// Highest audio channel on the master meter in dBFS, None on silence or without a master.
    pub master_peak_db: Option<f32>,
    // Also carried by take.finish. A short recording can end between two
    // meter polls and the next take may reset both counters.
    #[serde(default)]
    pub xruns: u32,
    #[serde(default)]
    pub capture_xruns: u32,
    /// Present only on successful take.finish if a monitored bridge was available.
    #[serde(default)]
    pub capture_plugins: Option<Box<CapturePlugins>>,
    pub record_enabled: bool,
    pub recording: bool,
}

/// Local, transient UI data. Deliberately separate from serializable Transport.
#[derive(Deserialize)]
pub struct CaptureTrace {
    pub offset: u64,
    pub skip: u64,
    pub data: String,
}

#[derive(Deserialize)]
pub struct EditorLevels {
    #[serde(default)]
    pub graphs: Vec<String>,
    pub route: String,
    pub slot: String,
    pub uri: String,
    pub values: Vec<(u32, f32)>,
}
#[derive(Deserialize, serde::Serialize)]
pub struct SpectrumTrace {
    pub token: u64,
    pub hz: Vec<f32>,
    pub tenths: std::collections::BTreeMap<String, Vec<i16>>,
}
/// Calls across one family of slots in this worker. Several slots can skip the
/// same period. Neither counter is a JACK xrun or a count of lost input frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct PluginAudio {
    pub late: u64,
    pub skipped: u64,
    pub failed: u32,
}
pub type WindowsAudio = PluginAudio;
/// Per-take late and skipped call deltas. Failed is the number of disabled
/// bridges at Stop. A missing family is unmeasured, not evidence of silence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct CapturePlugins {
    pub vst: Option<PluginAudio>,
    pub ace: Option<PluginAudio>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct NativeAudio {
    pub instances: u32,
    #[serde(flatten)]
    pub counts: PluginAudio,
}
#[derive(Deserialize)]
pub struct LiveMeter {
    #[serde(default)]
    pub windows_audio: Option<WindowsAudio>,
    #[serde(default)]
    pub native_audio: Option<NativeAudio>,
    #[serde(default)]
    pub windows_changed: bool,
    #[serde(default)]
    pub insert_latency: std::collections::BTreeMap<String, u32>,
    #[serde(default)]
    pub spectrum_trace: Option<Box<SpectrumTrace>>,
    #[serde(default)]
    pub editor: Option<Box<EditorLevels>>,
    #[serde(default)]
    pub editors: Vec<EditorLevels>,
    #[serde(flatten)]
    pub transport: Transport,
    pub input_peak_db: Option<f32>,
    pub trace: Option<CaptureTrace>,
    #[serde(default)]
    pub trace_channels: Vec<Option<CaptureTrace>>,
    #[serde(default)]
    pub midi_preview: Vec<[i64; 4]>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct FaderPass {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<FaderPass>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indices: Vec<u32>,
    pub track: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    pub mode: String,
    pub start: i64,
    pub held: bool,
    pub writing: bool,
    pub value: f64,
}

impl Transport {
    pub fn fader_pass(&self) -> Option<&FaderPass> {
        self.analysis.as_ref()?.fader_pass.as_ref()
    }
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Analysis {
    #[serde(default)]
    pub fader_pass: Option<FaderPass>,
    #[serde(default)]
    pub moving_faders: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub loop_play: bool,
    #[serde(default)]
    pub pass: u32,
    #[serde(default)]
    pub record_lead: i64,
    #[serde(default)]
    pub count_in_remaining: i64,
    #[serde(default)]
    pub output_latency: u32,
    #[serde(default)]
    pub range_play: bool,
    #[serde(default)]
    pub auto_return: bool,
    #[serde(default)]
    pub click: bool,
    #[serde(default)]
    pub export: Option<ExportReport>,
    pub bbt: [i64; 3],
    pub tc: [i64; 4],
    pub peaks: std::collections::BTreeMap<String, Option<f32>>,
    #[serde(default)]
    pub linked: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub maxima: std::collections::BTreeMap<String, Option<f32>>,
    #[serde(default)]
    pub monitoring: std::collections::BTreeMap<String, u8>,
    #[serde(default)]
    pub channels: std::collections::BTreeMap<String, Vec<Option<f32>>>,
    /// Native K/RMS, PPM or VU readings by audio channel, before scale offsets.
    #[serde(default)]
    pub indicators: std::collections::BTreeMap<String, Vec<Option<f32>>>,
    #[serde(default)]
    pub midi_activity: std::collections::BTreeMap<String, Vec<f32>>,
    pub bpm: f64,
    pub clock: bool,
    pub row: i32,
    pub spectrum: [u8; 32],
    pub pads: Vec<u8>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Loudness {
    pub output_db: f32,
    pub sample_dbfs: Option<f32>,
    pub true_dbtp: Option<f32>,
    pub integrated_lufs: Option<f32>,
    pub short_lufs: Option<f32>,
    pub momentary_lufs: Option<f32>,
    pub range_lu: Option<f32>,
    /// Integrated, short-term, momentary. Never retransmit the full graph
    /// on transport polling. export.analysis is the explicit read operation.
    #[serde(default, skip_serializing)]
    pub graph: std::sync::Arc<Vec<[Option<f32>; 3]>>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct ExportReport {
    /// Private response from the offline worker. Consumed before publishing.
    #[serde(default, skip_serializing)]
    pub smf_map: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<Loudness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_revision: Option<u64>,
    pub state: String,
    pub total: i64,
    pub start: i64,
    pub done: i64,
    pub post: bool,
    pub format: String,
    pub bits: u8,
    pub files: Vec<String>,
    pub reason: Option<String>,
    /// One component relative to the session copy's export directory.
    pub folder: Option<String>,
}
impl Transport {
    pub fn export(&self) -> Option<&ExportReport> {
        self.analysis.as_ref()?.export.as_ref()
    }
    pub fn exporting(&self) -> bool {
        self.export().is_some_and(|job| job.state == "running")
    }
}
/// Quarter-note ticks, pitch, duration, attack, channel, release.
pub type MusicNote = [i64; 6];
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MidiSource {
    pub clip: String,
    pub source: String,
    pub start: i64,
    pub duration: i64,
    pub bounds: [i64; 2],
    pub allowed: [i64; 2],
    pub notes: Vec<MusicNote>,
    /// Source tick, kind, number (or bank), value and MIDI channel. SysEx reports size only.
    pub events: Vec<(i64, String, i64, i64, i64)>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Clip {
    pub id: String,
    pub frame: i64,
    pub end_frame: i64,
    pub track: String,
    pub source: String,
    #[serde(default)]
    pub note_mode: String,
    pub name: String,
    #[serde(default)]
    pub region_name: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub opaque: bool,
    #[serde(default)]
    pub position_locked: bool,
    #[serde(default)]
    pub layer: u32,
    pub start: i64,
    pub length: i64,
    pub offset: i64,
    pub outputs: u32,
    pub locked: bool,
    pub notes: Vec<MusicNote>,
    #[serde(default)]
    pub note_frames: Vec<[i64; 2]>,
    pub cc: Vec<[i64; 4]>,
    /// Kind, CC or pitch number (-1 for channel events), MIDI channel and source interpolation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interpolation: Vec<(String, i64, i64, String)>,
    /// Clip tick, kind (pitch/pressure/poly), value, MIDI channel and key (-1 for channel events).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expression: Vec<(i64, String, i64, i64, i64)>,
    /// Clip tick, bank MSB, bank LSB, program, MIDI channel. All values are zero based.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<[i64; 5]>,
    pub pins: Vec<i32>,
    pub octet: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Stem {
    pub id: String,
    pub name: String,
    pub gain: f64,
    pub writable: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Parameter {
    #[serde(default)]
    pub entry_steps: u32,
    #[serde(default)]
    pub increments: [f64; 2],
    pub index: u32,
    pub label: String,
    pub value: f64,
    pub unit: f64,
    pub writable: bool,
    pub min: f64,
    pub max: f64,
    pub normal: f64,
    pub toggle: bool,
    pub integer: bool,
    pub display: String,
    #[serde(default)]
    pub automation: Option<PluginLane>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PluginLane {
    pub play: bool,
    pub step: bool,
    pub beats: bool,
    // Snapshot frame, interface and native values. Never synthesize DSP from this.
    pub points: Vec<(i64, f64, f64)>,
}
impl PluginLane {
    fn same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.play == b.play
                    && a.step == b.step
                    && a.beats == b.beats
                    && a.points.len() == b.points.len()
                    && a.points.iter().zip(&b.points).all(|(p, q)| {
                        p.0 == q.0
                            && (p.1 - q.1).abs() < 0.00001
                            && (p.2 - q.2).abs() < 0.00001 * p.2.abs().max(1.)
                    })
            }
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct CueSend {
    pub id: String,
    pub post: bool,
    pub enabled: bool,
    pub pan: Option<f64>,
    #[serde(flatten)]
    pub level: AuxSend,
}
impl CueSend {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.post == other.post
            && self.enabled == other.enabled
            && AuxSend::same(Some(&self.level), Some(&other.level))
            && (self.pan.unwrap_or(-1.) - other.pan.unwrap_or(-1.)).abs() < 0.000001
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct SendPan {
    pub linked: bool,
    pub writable: bool,
    pub position: f64,
}
impl SendPan {
    fn same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (Some(l), Some(r)) => {
                l.linked == r.linked
                    && l.writable == r.writable
                    && (!l.writable || (l.position - r.position).abs() < 0.000001)
            }
            (None, None) => true,
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct SendPorts {
    pub connected: Vec<(u32, String)>,
    pub remembered: Vec<(u32, String)>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct AuxSend {
    #[serde(default, skip_serializing)]
    pub jack: Option<SendPorts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panning: Option<SendPan>,
    pub target: String,
    pub gain: f64,
    pub max: f64,
    pub writable: bool,
}
impl AuxSend {
    fn same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (Some(l), Some(r)) => {
                l.target == r.target
                    && SendPan::same(l.panning.as_ref(), r.panning.as_ref())
                    && l.writable == r.writable
                    && (!l.writable || (l.gain - r.gain).abs() < 0.000001)
            }
            (None, None) => true,
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PinLayout {
    pub manual: bool,
    pub strict: bool,
    pub sidechain: bool,
    pub sc: Vec<Vec<(String, u32)>>,
    pub keys: Vec<Vec<(String, String)>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory: Vec<String>,
    #[serde(default, skip_serializing)]
    pub port_controls: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_count: Vec<u32>,
    // Port names are for the local picker. Scripts can only see counts.
    #[serde(default, skip_serializing)]
    pub external_sc: Vec<Vec<String>>,
    #[serde(default, skip_serializing)]
    pub sc_hints: Vec<Vec<String>>,
    #[serde(flatten)]
    pub audio: PinPlane,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi: Option<PinPlane>,
}

impl PinLayout {
    // The verification process uses Dummy and never connects to JACK.
    // Live names can move into disconnected hints as a client disappears.
    // Keep detector ports, internal links, sends and both maps exact.
    fn same_saved(a: Option<&Self>, b: Option<&Self>) -> bool {
        if a == b {
            return true;
        }
        let stable = |p: &Self| {
            let mut wiring = p.clone();
            wiring.external_count.clear();
            wiring.external_sc.clear();
            wiring.sc_hints.clear();
            wiring
        };
        a.map(stable) == b.map(stable)
    }
}

// The original unqualified fields always refer to the audio pins.
impl std::ops::Deref for PinLayout {
    type Target = PinPlane;
    fn deref(&self) -> &PinPlane {
        &self.audio
    }
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PinPlane {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bypass: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidechains: Option<u32>,
    pub sinks: Vec<(String, bool)>,
    pub sources: Vec<String>,
    pub incoming: Vec<Vec<Option<u32>>>,
    pub outgoing: Vec<Vec<Option<u32>>>,
    pub thru: Vec<Option<u32>>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MeterPort {
    pub index: u32,
    pub label: String,
    pub min: f32,
    pub max: f32,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PortInsert {
    pub width: u32,
    pub sends: u32,
    pub returns: u32,
    pub measured: u32,
    #[serde(skip_serializing)]
    pub input: SendPorts,
    #[serde(skip_serializing)]
    pub output: SendPorts,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Slot {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub soundfont: String,
    #[serde(default)]
    pub soundfont_missing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_insert: Option<Box<PortInsert>>,
    #[serde(default)]
    pub latency: u32,
    #[serde(default)]
    pub vst3: bool,
    #[serde(default)]
    pub windows: bool,
    #[serde(default)]
    pub editor_open: bool,
    #[serde(default)]
    pub instances: u32,
    #[serde(default)]
    pub midi_in: u32,
    #[serde(default)]
    pub midi_out: u32,
    #[serde(default)]
    pub inline_display: bool,
    #[serde(default)]
    pub frozen: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meters: Vec<MeterPort>,
    #[serde(default)]
    pub pins: Option<Box<PinLayout>>,
    #[serde(default)]
    pub aux: Option<AuxSend>,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub uri: String,
    pub id: String,
    pub name: String,
    pub kind: String,
    pub inputs: u32,
    pub outputs: u32,
    pub enabled: bool,
    pub controls: Vec<Parameter>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Playlist {
    pub id: String,
    #[serde(default)]
    pub group: String,
    pub name: String,
    pub active: bool,
    pub regions: u32,
    pub writable: bool,
}

impl Playlist {
    // SessionPlaylists::add_state omits empty, unused take lanes.
    fn stored(&self) -> bool {
        self.active || self.regions > 0
    }
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PortHint {
    pub input: bool,
    pub midi: bool,
    pub channel: u32,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PortEffect {
    pub slot: String,
    pub channel: u32,
    pub input: bool,
    pub uri: String,
    pub value: f64,
    pub connected: bool,
    #[serde(default, skip_serializing)]
    pub local: String,
    #[serde(default, skip_serializing)]
    pub ports: Vec<String>,
    #[serde(default, skip_serializing)]
    pub hint: String,
}
impl PortEffect {
    // The local JACK end is deliberately unplugged on reopen.
    fn same_saved(&self, other: &Self) -> bool {
        self.slot == other.slot
            && self.channel == other.channel
            && self.input == other.input
            && self.uri == other.uri
            && (self.value - other.value).abs() < 0.0001
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MidiChannelFilter {
    pub mode: String,
    pub mask: u16,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MidiFilters {
    pub input: MidiChannelFilter,
    pub playback: MidiChannelFilter,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MidiChase {
    pub enabled: bool,
    pub available: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Strip {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_chase: Option<MidiChase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_filter: Option<MidiFilters>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub io_processors: Vec<PortEffect>,
    /// Disconnected names stay local, just like live external endpoints.
    #[serde(default, skip_serializing)]
    pub port_hints: Vec<PortHint>,
    #[serde(default)]
    pub foldback: bool,
    #[serde(default)]
    pub cue_sends: Vec<CueSend>,
    #[serde(default)]
    pub playlists: Vec<Playlist>,
    pub id: String,
    pub name: String,
    pub order: u32,
    #[serde(default)]
    pub comment: String,
    pub color: u32,
    pub hidden: bool,
    #[serde(default = "strip_active")]
    pub active: bool,
    pub master: bool,
    pub bus: bool,
    #[serde(default)]
    pub recordable: bool,
    #[serde(default)]
    pub midi_track: bool,
    #[serde(default)]
    pub record_safe: bool,
    #[serde(default)]
    pub frozen: bool,
    #[serde(default)]
    pub monitor: u8,
    #[serde(default)]
    pub monitor_state: u8,
    #[serde(default)]
    pub monitor_writable: bool,
    pub inputs: u32,
    pub outputs: u32,
    pub input: String,
    pub output: String,
    #[serde(default)]
    pub patch: Vec<(u32, String, u32)>,
    #[serde(default)]
    pub midi_inputs: u32,
    #[serde(default)]
    pub midi_outputs: u32,
    #[serde(default)]
    pub midi_patch: Vec<(u32, String, u32)>,
    /// Session-owned Scene out only. Never expose a device name here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scene_inputs: Vec<u32>,
    #[serde(default, skip_serializing)]
    pub midi_external_in: Vec<(u32, String)>,
    #[serde(default, skip_serializing)]
    pub midi_external_out: Vec<(u32, String)>,
    #[serde(default, skip_serializing)]
    pub external_in: Vec<(u32, String)>,
    #[serde(default, skip_serializing)]
    pub external_out: Vec<(u32, String)>,
    pub gain: f64,
    pub max: f64,
    pub writable: bool,
    pub mute: bool,
    pub solo: bool,
    pub can_solo: bool,
    #[serde(default)]
    pub mute_points: u32,
    #[serde(default)]
    pub implicit_mute: bool,
    #[serde(default)]
    pub implicit_solo: bool,
    pub isolate: bool,
    pub safe: bool,
    pub polarity: Vec<bool>,
    pub pan: Option<f64>,
    #[serde(default)]
    pub pan_writable: bool,
    #[serde(default)]
    pub stereo_mode: String,
    #[serde(default)]
    pub pan_bypass: bool,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub width_writable: bool,
    #[serde(default)]
    pub trim: Option<f64>,
    #[serde(default)]
    pub trim_writable: bool,
    #[serde(default)]
    pub meter_channels: usize,
    #[serde(default)]
    pub meter_point: String,
    #[serde(default)]
    pub meter_type: String,
    #[serde(default)]
    pub meter_midi: usize,
    pub slots: Vec<Slot>,
}
fn strip_active() -> bool {
    true
}
impl Strip {
    pub fn lane_driven(&self, index: u32) -> bool {
        self.slots
            .iter()
            .find(|s| s.kind == "fader")
            .and_then(|s| s.controls.iter().find(|p| p.index == index))
            .and_then(|p| p.automation.as_ref())
            .is_some_and(|a| a.play && !a.points.is_empty())
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    #[default]
    Position,
    Range,
    Cd,
    Cue,
    Section,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MidiScene {
    pub channel: i32,
    pub bank: i32,
    pub program: i32,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Marker {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_scene: Option<MidiScene>,
    #[serde(default)]
    pub cd_info: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub configurable: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub bbt: Option<[i64; 3]>,
    #[serde(default)]
    pub end_bbt: Option<[i64; 3]>,
    #[serde(default)]
    pub kind: MarkerKind,
    #[serde(default)]
    pub cue: Option<i32>,
    pub id: String,
    pub end: i64,
    pub editable: bool,
    pub name: String,
    pub frame: i64,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Effect {
    pub key: u16,
    #[serde(default = "lv2_format")]
    pub format: String,
    pub name: String,
    pub uri: String,
    pub maker: String,
    pub category: String,
    pub inputs: u32,
    pub outputs: u32,
}
fn lv2_format() -> String {
    "LV2".into()
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MixScene {
    pub slot: u8,
    pub stored: bool,
    pub name: String,
    pub last: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct RouteGroup {
    pub id: String,
    pub name: String,
    pub tracks: Vec<String>,
    pub rgb: u32,
    pub active: bool,
    pub gain: bool,
    pub relative: bool,
    pub mute: bool,
    pub solo: bool,
    pub select: bool,
    pub color: bool,
    pub protected: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Vca {
    pub id: String,
    pub number: u32,
    pub name: String,
    pub rgb: u32,
    pub gain: f64,
    pub max: f64,
    pub writable: bool,
    pub removable: bool,
    pub solo: bool,
    pub mute: bool,
    pub implicit_solo: bool,
    pub implicit_mute: bool,
    pub members: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct MonitorChannel {
    pub cut: bool,
    pub dim: bool,
    pub solo: bool,
    pub invert: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct ControlRoom {
    pub cut: bool,
    pub dim: bool,
    pub mono: bool,
    pub channels: [MonitorChannel; 2],
    pub gain: f64,
    pub max: f64,
    pub writable: bool,
    pub attenuation: f64,
    pub boost: f64,
    pub background: f64,
    pub listen: String,
}
impl ControlRoom {
    // Listen position belongs to the engine profile. Compare the controls
    // serialized by Session, allowing float conversion in Ardour XML.
    fn matches(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (Some(l), Some(r)) => {
                l.cut == r.cut
                    && l.dim == r.dim
                    && l.mono == r.mono
                    && l.channels == r.channels
                    && (l.gain - r.gain).abs() < 1e-6
                    && (l.attenuation - r.attenuation).abs() < 1e-6
                    && (l.boost - r.boost).abs() < 1e-6
            }
            (None, None) => true,
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct PitchMode {
    pub intervals: u16,
    pub name: String,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct SessionKey {
    pub root: u8,
    pub intervals: u16,
    pub modes: Vec<PitchMode>,
}
impl SessionKey {
    pub fn contains(&self, pitch: u8) -> bool {
        self.intervals & (1 << ((pitch % 12 + 12 - self.root % 12) % 12)) != 0
    }
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct BridgeOptions {
    pub midi: bool,
    pub busses: bool,
    pub master: bool,
    pub rec: bool,
    pub mute: bool,
    pub solo: bool,
    pub monitor: bool,
    pub fader: bool,
    pub name: bool,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct SessionProperties {
    #[serde(default)]
    pub key: Option<SessionKey>,
    #[serde(default)]
    pub meterbridge: Option<BridgeOptions>,
    pub timecode: String,
    pub frames: f64,
    pub drop: bool,
    pub offset: i64,
    pub transport_fades: bool,
    pub monitor_fades: bool,
    pub region_fades: bool,
    pub show_fades: bool,
    pub take: bool,
    pub prefix: String,
    pub number: bool,
    pub midi_opaque: bool,
    pub count_in: bool,
    pub auto_input: bool,
    pub monitor: bool,
    pub file: String,
    pub bits: u8,
}
pub type Pattern = Vec<Vec<u16>>;

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Tuning {
    pub id: String,
    pub scl: String,
    pub kbm: String,
    /// Per MIDI key: highlight (-1 unmapped, 0 outside, 1 member, 2 root), degree, microhertz.
    pub keys: Vec<[i64; 3]>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct Music {
    #[serde(default)]
    pub tuning: Option<Tuning>,
    #[serde(default)]
    pub tunings: Vec<String>,
    #[serde(default)]
    pub soundfonts: Vec<String>,
    /// Eight session banks, None means stored in an unsupported format.
    #[serde(default)]
    pub patterns: Vec<Option<Pattern>>,
    // Local worker configuration. Never include a prefix path in Lua/MCP replies.
    #[serde(default, skip_serializing)]
    pub windows_prefix: Option<PathBuf>,
    #[serde(default)]
    pub windows_used: bool,
    #[serde(default)]
    pub properties: Option<SessionProperties>,
    #[serde(default)]
    pub room: Option<ControlRoom>,
    #[serde(default)]
    pub output_db: Option<f32>,
    #[serde(default)]
    pub output_post: bool,
    #[serde(default)]
    pub vcas: Vec<Vca>,
    #[serde(default)]
    pub cycle: Option<Marker>,
    #[serde(default)]
    pub punch_range: Option<Marker>,
    #[serde(default)]
    pub punch_in: bool,
    #[serde(default)]
    pub punch_out: bool,
    #[serde(default)]
    pub groups: Vec<RouteGroup>,
    #[serde(default)]
    pub mixes: Vec<MixScene>,
    #[serde(default)]
    pub record_mode: String,
    #[serde(default)]
    pub auto_input: bool,
    #[serde(default)]
    pub session_monitor: u8,
    #[serde(default)]
    pub effects: Vec<Effect>,
    pub console: Vec<Strip>,
    #[serde(default)]
    pub hidden_locations: Vec<Marker>,
    #[serde(default)]
    pub bounds_bbt: Option<[[i64; 3]; 2]>,
    pub markers: Vec<Marker>,
    pub ranges: Vec<Marker>,
    pub origin: i64,
    pub fps: f64,
    pub tc_rate: u32,
    pub drop: bool,
    pub offset: i64,
    pub tempos: Vec<TempoPoint>,
    pub bpm: f64,
    pub ppqn: i64,
    pub meter: [i64; 2],
    pub simple: bool,
    pub scenes: Vec<i32>,
    pub clips: Vec<Clip>,
    pub buses: Vec<Stem>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
pub struct TempoPoint {
    pub tick: i64,
    pub frame: i64,
    pub bpm: f64,
    pub ramp: bool,
}
impl Music {
    pub fn same_console(&self, b: &Self) -> bool {
        ControlRoom::matches(self.room.as_ref(), b.room.as_ref())
            && self.properties == b.properties
            && self.groups == b.groups
            && self.record_mode == b.record_mode
            && self.auto_input == b.auto_input
            && self.session_monitor == b.session_monitor
            && self
                .mixes
                .iter()
                .map(|m| (m.slot, m.stored, &m.name))
                .eq(b.mixes.iter().map(|m| (m.slot, m.stored, &m.name)))
            && self
                .console
                .iter()
                .map(|r| &r.id)
                .eq(b.console.iter().map(|r| &r.id))
            && self.console.iter().all(|l| {
                b.console.iter().find(|r| r.id == l.id).is_some_and(|r| {
                    l.name == r.name
                        && l.comment == r.comment
                        && l.color == r.color
                        && l.meter_point == r.meter_point
                        && l.meter_type == r.meter_type
                        && l.midi_filter == r.midi_filter
                        && l.midi_chase == r.midi_chase
                        && l.io_processors.len() == r.io_processors.len()
                        && l.io_processors.iter().all(|p| r.io_processors.iter().any(|q| p.same_saved(q)))
                        && l.patch == r.patch
                        && l.midi_patch == r.midi_patch
                        && l.scene_inputs == r.scene_inputs
                        && l.midi_inputs == r.midi_inputs
                        && l.midi_outputs == r.midi_outputs
                        && (l.lane_driven(2) || l.mute == r.mute)
                        && l.isolate == r.isolate
                        && l.safe == r.safe
                        && l.record_safe == r.record_safe
                        && l.frozen == r.frozen
                        && l.monitor == r.monitor
                        && l.mute_points == r.mute_points
                        && l.playlists
                            .iter()
                            .filter(|p| p.stored())
                            .eq(r.playlists.iter().filter(|p| p.stored()))
                        && l.polarity == r.polarity
                        && (l.gain - r.gain).abs() < 1e-6
                        && (l.lane_driven(3)
                            || (l.pan.unwrap_or(0.5) - r.pan.unwrap_or(0.5)).abs() < 1e-6)
                        && (l.lane_driven(1)
                            || (l.trim.unwrap_or(1.) - r.trim.unwrap_or(1.)).abs() < 0.00001)
                        && l.stereo_mode == r.stereo_mode
                        && l.pan_bypass == r.pan_bypass
                        && l.width.is_some() == r.width.is_some()
                        && (l.lane_driven(4)
                            || (l.width.unwrap_or(0.) - r.width.unwrap_or(0.)).abs() < 0.000001)
                        && l.foldback == r.foldback
                        && l.cue_sends.len() == r.cue_sends.len()
                        && l.cue_sends
                            .iter()
                            .all(|u| r.cue_sends.iter().any(|v| u.same(v)))
                        && l.slots.len() == r.slots.len()
                        && l.slots.iter().zip(&r.slots).all(|(x, y)| {
                            x.id == y.id
                                // Measured latency depends on the current audio block size.
                                && x.port_insert.as_ref().map(|p|p.width)==y.port_insert.as_ref().map(|p|p.width)
                                && AuxSend::same(x.aux.as_ref(), y.aux.as_ref())
                                && PinLayout::same_saved(x.pins.as_deref(), y.pins.as_deref())
                                && x.alias == y.alias
                                && x.soundfont == y.soundfont
                                && x.soundfont_missing == y.soundfont_missing
                                && x.uri == y.uri
                                && x.enabled == y.enabled
                                && x.frozen == y.frozen
                                && x.controls.len() == y.controls.len()
                                && x.controls.iter().zip(&y.controls).all(|(a, b)| {
                                    a.index == b.index
                                        && a.writable == b.writable
                                        && PluginLane::same(
                                            a.automation.as_ref(),
                                            b.automation.as_ref(),
                                        )
                                        && (!a.writable || (a.unit - b.unit).abs() < 0.0001)
                                })
                        })
                })
            })
    }
    pub fn same_content(&self, b: &Self) -> bool {
        (self.bpm - b.bpm).abs() < 0.0001
            && self.tempos.len() == b.tempos.len()
            && self.tempos.iter().zip(&b.tempos).all(|(l, r)| {
                l.tick == r.tick
                    && l.frame == r.frame
                    && l.ramp == r.ramp
                    && (l.bpm - r.bpm).abs() < 0.0001
            })
            && self.ppqn == b.ppqn
            && self.hidden_locations == b.hidden_locations
            && self.markers == b.markers
            && self.ranges == b.ranges
            && self.cycle == b.cycle
            && self.punch_range == b.punch_range
            && self.punch_in == b.punch_in
            && self.punch_out == b.punch_out
            && self.meter == b.meter
            && self.simple == b.simple
            && self.scenes == b.scenes
            && self.tuning == b.tuning
            && self.patterns == b.patterns
            && self.clips == b.clips
            && self.buses.len() == b.buses.len()
            && self
                .buses
                .iter()
                .zip(&b.buses)
                .all(|(l, r)| l.id == r.id && l.name == r.name && (l.gain - r.gain).abs() < 1e-6)
    }
}
#[derive(Debug, Deserialize)]
pub struct Session {
    pub uuid: String,
    pub name: String,
    pub rate: u32,
    pub block_size: u32,
    pub start: i64,
    pub end: i64,
    pub tracks: Vec<Track>,
    pub transport: Transport,
    pub dirty: bool,
    pub undo: bool,
    pub redo: bool,
    #[serde(default)]
    pub follow_regions: bool,
    #[serde(default)]
    pub cue_version: u64,
    #[serde(default)]
    pub review_version: u64,
}

#[derive(Debug)]
pub struct Snapshot {
    pub version: Version,
    pub session: Session,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Protocol,
    Rejected { code: String, version: Version },
    Timeout,
    Closed,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "engine I/O error: {e}"),
            Self::Protocol => write!(f, "incompatible or invalid engine response"),
            Self::Rejected { code, version } => write!(
                f,
                "engine rejected command ({code}, revision {})",
                version.revision
            ),
            Self::Timeout => write!(f, "engine timeout, last operation unconfirmed"),
            Self::Closed => write!(f, "engine closed"),
        }
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

#[derive(Deserialize)]
struct Reply {
    v: u32,
    id: u64,
    version: Version,
    #[serde(default)]
    result: Value,
    error: Option<String>,
}

fn read_reply(input: &mut impl BufRead) -> Result<Reply> {
    let mut line = Vec::new();
    if input.take(MAX_REPLY + 1).read_until(b'\n', &mut line)? == 0 {
        return Err(Error::Closed);
    }
    if line.len() as u64 > MAX_REPLY || !line.ends_with(b"\n") {
        return Err(Error::Protocol);
    }
    serde_json::from_slice(&line).map_err(|_| Error::Protocol)
}

// Exactly one request in flight. Both pipe operations are off the caller's
// thread, so a stalled child cannot block the timeout or shutdown path.
fn exchange(
    mut stdin: ChildStdin,
    stdout: ChildStdout,
    requests: Receiver<Vec<u8>>,
    replies: Sender<Result<Reply>>,
) {
    let mut input = BufReader::new(stdout);
    for line in requests {
        let reply = stdin
            .write_all(&line)
            .map_err(Error::Io)
            .and_then(|_| read_reply(&mut input));
        let failed = reply.is_err();
        if replies.send(reply).is_err() || failed {
            break;
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct LivePorts {
    #[serde(default)]
    pub midi_inputs: Vec<String>,
    #[serde(default)]
    pub midi_outputs: Vec<String>,
    #[serde(default)]
    pub midi_sources: Vec<String>,
    #[serde(default)]
    pub midi_sinks: Vec<String>,
    #[serde(default)]
    pub app_sources: Vec<String>,
    #[serde(default)]
    pub app_sinks: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub pairs: Vec<[String; 2]>,
    pub active_output: [String; 2],
    pub plugins: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Dummy,
    Import,
    Live,
    Verify,
    Render,
}

/// One process per snapshot. Stop and close can always use the current activation.
/// No request is retried on loss of the pipe, including a save in progress.
pub struct Engine {
    child: Child,
    tx: Option<Sender<Vec<u8>>>,
    rx: Receiver<Result<Reply>>,
    next: u64,
    version: Version,
    hello: Option<Hello>,
}

static EDITOR_DISPLAY: std::sync::OnceLock<(String, PathBuf)> = std::sync::OnceLock::new();
/// The live GPUI process owns this private server for the whole engine lifetime.
pub fn set_editor_display(name: String, auth: PathBuf) {
    let _ = EDITOR_DISPLAY.set((name, auth));
}
pub fn windows_data_home() -> Option<PathBuf> {
    std::env::var_os("DAWLAB_WINDOWS_DATA_HOME")
        .filter(|p| !p.is_empty())
        .or_else(|| std::env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .filter(|p| p.is_absolute())
}

impl Engine {
    /// Accept only a copy made by copy_session. The host checks it again under its directory lock.
    pub fn open(program: &Path, copy: &Path) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Dummy, None)
    }

    /// Use Dummy's offline clock for non-interactive import and verification.
    /// Older hosts still check and load the same copy at normal speed.
    pub fn open_for_import(program: &Path, copy: &Path) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Import, None)
    }

    /// Only for the local live recorder. Opening detaches hardware on the copy.
    pub fn open_live(program: &Path, copy: &Path) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Live, None)
    }
    /// Reopen the finished copy on Dummy. No connection to the user's graph.
    pub fn verify_live(program: &Path, copy: &Path) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Verify, None)
    }
    /// Open a disposable render copy. Unlike verify_live, this strips
    /// device connections from the on-disk XML before starting Dummy.
    pub fn render_copy(program: &Path, copy: &Path) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Render, None)
    }
    /// Follow the running engine even if a different prefix was activated for the next session.
    pub fn verify_with_prefix(program: &Path, copy: &Path, prefix: Option<&Path>) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Verify, prefix)
    }
    pub fn render_with_prefix(program: &Path, copy: &Path, prefix: Option<&Path>) -> Result<Self> {
        Self::open_mode(program, copy, Mode::Render, prefix)
    }
    fn open_mode(
        program: &Path,
        copy: &Path,
        mode: Mode,
        pinned_prefix: Option<&Path>,
    ) -> Result<Self> {
        let offline = matches!(mode, Mode::Import | Mode::Verify | Mode::Render);
        let live = mode == Mode::Live;
        let copy = copy.canonicalize()?;
        let name = copy
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::other("invalid snapshot name"))?;
        let marker = copy.with_file_name(MARKER);
        let meta = marker.symlink_metadata()?;
        if copy.extension().is_none_or(|e| e != "ardour")
            || !meta.is_file()
            || meta.len() != name.len() as u64
            || name != fs::read_to_string(marker)?
        {
            return Err(io::Error::other("expected a DAW Lab copy").into());
        }
        let mut cmd = Command::new(program.canonicalize()?);
        cmd.arg(copy).env_clear();
        if (live || matches!(mode, Mode::Verify | Mode::Render))
            && let Some(data) = windows_data_home()
        {
            // The local native-host policy still applies with Wine disabled.
            cmd.env("DAWLAB_HOST_DATA_HOME", data);
        }
        if (live || matches!(mode, Mode::Verify | Mode::Render))
            && std::env::var_os("DAWLAB_DISABLE_WINDOWS").as_deref()
                != Some(std::ffi::OsStr::new("1"))
            && let Some(data) = windows_data_home()
        {
            cmd.env("DAWLAB_WINDOWS_DATA_HOME", data);
            if let Some(path) = pinned_prefix {
                cmd.env("DAWLAB_GPUI_PINNED_PREFIX", path);
            }
            if let Some((display, auth)) = EDITOR_DISPLAY.get() {
                cmd.env("DISPLAY", display).env("XAUTHORITY", auth);
            } else {
                for key in ["DISPLAY", "XAUTHORITY"] {
                    if let Some(v) = std::env::var_os(key) {
                        cmd.env(key, v);
                    }
                }
            }
        }
        if live {
            cmd.arg("--live").env(
                "XDG_RUNTIME_DIR",
                std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default(),
            );
        } else if matches!(mode, Mode::Verify | Mode::Render) {
            cmd.arg("--verify");
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, requests) = mpsc::channel();
        let (replies, rx) = mpsc::channel();
        let mut engine = Self {
            child,
            tx: Some(tx),
            rx,
            next: 0,
            version: Version {
                instance: String::new(),
                revision: 0,
            },
            hello: None,
        };
        thread::Builder::new()
            .name("lab-engine-io".into())
            .spawn(move || exchange(stdin, stdout, requests, replies))?;
        let hello: Hello = engine.call(None, "hello", &[])?;
        if hello.backend != (if live { "JACK" } else { "Dummy" })
            || (live
                && ![
                    "live.ports",
                    "live.output",
                    "take.start",
                    "take.finish",
                    "mixer.mute",
                    "transport.auto_play",
                    "music.snapshot",
                    "music.edit",
                    "music.scene",
                    "music.frame",
                    "console.edit",
                    "console.displays",
                    "clip.edit",
                    "clip.shapes",
                ]
                .iter()
                .all(|op| hello.ops.iter().any(|s| s == op)))
            || (matches!(mode, Mode::Verify | Mode::Render)
                && (hello.minor < 8 || !hello.ops.iter().any(|op| op == "music.snapshot")))
            || hello.unit != "samples"
            || hello.pid != engine.child.id()
            || !OPS.iter().all(|op| hello.ops.iter().any(|s| s == op))
        {
            return Err(Error::Protocol);
        }
        let open = if mode == Mode::Render {
            if !hello.ops.iter().any(|op| op == "session.open_render_copy") {
                return Err(Error::Protocol);
            }
            "session.open_render_copy"
        } else if offline && hello.ops.iter().any(|op| op == "session.open_offline") {
            "session.open_offline"
        } else {
            "session.open"
        };
        engine.hello = Some(hello);
        if !engine.call::<bool>(None, open, &[])? {
            return Err(Error::Protocol);
        }
        Ok(engine)
    }

    pub fn hello(&self) -> &Hello {
        self.hello.as_ref().unwrap()
    }

    fn call<T: DeserializeOwned>(
        &mut self,
        version: Option<&Version>,
        op: &str,
        args: &[Value],
    ) -> Result<T> {
        let expected = version.unwrap_or(&self.version);
        let id = self.next;
        let mut q = json!([1, id, expected.instance, expected.revision, op]);
        q.as_array_mut().unwrap().extend_from_slice(args);
        let mut line = q.to_string().into_bytes();
        line.push(b'\n');
        let limit = self
            .hello
            .as_ref()
            .and_then(|h| h.max_request)
            .unwrap_or(4096)
            .min(64 * 1024);
        if line.len() > limit {
            return Err(Error::Protocol);
        }
        self.next += 1;
        let analysis = matches!(
            op,
            "clip.fx_list"
                | "clip.fx_wave"
                | "clip.inspect"
                | "clip.spectrum"
                | "clip.loudness"
                | "clip.find_silence"
                | "clip.find_onsets"
                | "clip.next_transient"
        ) || (op == "console.edit"
            && args.first().is_some_and(|q| q["op"] == "console.freeze"))
            || (op == "clip.edit"
                && args.first().is_some_and(|q| {
                    matches!(
                        q["op"].as_str(),
                        Some(
                            "clip.import_batch"
                                | "clip.import_stamped"
                                | "clip.normalize"
                                | "clip.strip_silence"
                                | "clip.split_onsets"
                                | "clip.reverse"
                                | "clip.timefx"
                                | "clip.bounce"
                        )
                    )
                }));
        let response = (|| {
            self.tx
                .as_ref()
                .ok_or(Error::Closed)?
                .send(line)
                .map_err(|_| Error::Closed)?;
            let reply = self
                .rx
                .recv_timeout(Duration::from_secs(if op == "film.sync" || analysis {
                    300
                } else if op.starts_with("session.open")
                    || op == "session.save"
                    || op == "console.edit"
                        && args.first().is_some_and(|q| {
                            matches!(
                                q["op"].as_str(),
                                Some(
                                    "console.insert"
                                        | "console.insert_at"
                                        | "console.insert_chain"
                                        | "console.windows_editor"
                                        | "console.windows_refresh"
                                        | "console.clone"
                                        | "console.clone_at"
                                )
                            )
                        })
                {
                    90
                } else {
                    15
                }))
                .map_err(|e| match e {
                    mpsc::RecvTimeoutError::Disconnected => Error::Closed,
                    mpsc::RecvTimeoutError::Timeout => Error::Timeout,
                })??;
            if reply.v != 1
                || reply.id != id
                || reply.version.instance.is_empty()
                || (id != 0 && reply.version.instance != self.version.instance)
                || reply.version.revision < self.version.revision
            {
                return Err(Error::Protocol);
            }
            self.version = reply.version;
            if let Some(code) = reply.error {
                return Err(Error::Rejected {
                    code,
                    version: self.version.clone(),
                });
            }
            serde_json::from_value(reply.result).map_err(|_| Error::Protocol)
        })();
        if !matches!(response, Ok(_) | Err(Error::Rejected { .. })) {
            self.shutdown(Duration::ZERO).ok();
        }
        response
    }

    fn state(&mut self, v: Option<&Version>, op: &str, args: &[Value]) -> Result<Snapshot> {
        let session = self.call(v, op, args)?;
        Ok(Snapshot {
            version: self.version.clone(),
            session,
        })
    }

    pub fn snapshot(&mut self) -> Result<Snapshot> {
        self.state(None, "session.snapshot", &[])
    }

    pub fn regions(&mut self, v: &Version) -> Result<Vec<AudioRegion>> {
        self.call(Some(v), "session.regions", &[])
    }

    /// The caller has staged a single closed WAV under the fixed name in
    /// the private copy. No arbitrary path or record-enable crosses the wire.
    pub fn append_take(&mut self, v: &Version) -> Result<Snapshot> {
        self.state(Some(v), "take.append", &[])
    }

    pub fn music(&mut self, v: &Version) -> Result<Music> {
        self.call(Some(v), "music.snapshot", &[])
    }
    pub fn music_source(&mut self, v: &Version, query: Value) -> Result<MidiSource> {
        if !self.hello().ops.iter().any(|op| op == "music.source") {
            return Err(Error::Rejected {
                code: "unsupported_midi_source".into(),
                version: self.version.clone(),
            });
        }
        self.call(Some(v), "music.source", &[query])
    }
    pub fn midnam(&mut self, v: &Version, query: Value) -> Result<Value> {
        if !self.hello().ops.iter().any(|op| op == "music.midnam") {
            return Err(Error::Rejected {
                code: "unsupported_midnam".into(),
                version: self.version.clone(),
            });
        }
        self.call(Some(v), "music.midnam", &[query])
    }
    pub fn frame_at_tick(&mut self, v: &Version, tick: i64) -> Result<i64> {
        self.call(Some(v), "music.frame", &[json!(tick)])
    }
    pub fn console_inline(
        &mut self,
        v: &Version,
        visible: &[(String, String, u64)],
    ) -> Result<std::collections::BTreeMap<String, (u64, String)>> {
        if !self.hello().ops.iter().any(|op| op == "console.inline") {
            return Ok(Default::default());
        }
        self.call(Some(v), "console.inline", &[json!(visible)])
    }
    pub fn console_displays(
        &mut self,
        v: &Version,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        self.call(Some(v), "console.displays", &[])
    }
    pub fn clip_shape_page<T: DeserializeOwned>(&mut self, v: &Version, first: usize) -> Result<T> {
        let q = if self.hello().shape_rows == 1 {
            json!({"rows": first})
        } else {
            json!(first)
        };
        self.call(Some(v), "clip.shapes", &[q])
    }
    pub fn clip_shapes(&mut self, v: &Version, first: usize) -> Result<Value> {
        self.call(Some(v), "clip.shapes", &[json!(first)])
    }
    pub fn source_page(&mut self, v: &Version, first: usize) -> Result<Value> {
        self.call(Some(v), "clip.shapes", &[json!({"parents":first})])
    }
    /// Only the isolated Dummy worker advertises the render protocol.
    pub fn start_export(&mut self, plan: Value) -> Result<ExportReport> {
        self.call(None, "export.start", &[plan])
    }
    pub fn poll_export(&mut self, cancel: bool) -> Result<ExportReport> {
        self.call(
            None,
            if cancel {
                "export.cancel"
            } else {
                "export.poll"
            },
            &[],
        )
    }
    pub fn analyze_regions(&mut self, v: &Version, op: &str, query: Value) -> Result<Value> {
        match op {
            "clip.fx_list"
            | "clip.fx_wave"
            | "clip.inspect"
            | "clip.spectrum"
            | "clip.loudness"
            | "clip.find_silence"
            | "clip.find_onsets"
            | "clip.next_transient" => self.call(Some(v), op, &[query]),
            _ => Err(Error::Protocol),
        }
    }
    pub fn clip_edit(&mut self, v: &Version, edit: Value) -> Result<Snapshot> {
        self.state(Some(v), "clip.edit", &[edit])
    }
    /// Local, transient edit. Null cancels. An older host can still commit on release.
    pub fn console_preview(&mut self, v: &Version, edit: Value) -> Result<bool> {
        if !self.hello().ops.iter().any(|op| op == "console.preview") {
            return Ok(false);
        }
        self.call(Some(v), "console.preview", &[edit])
    }
    pub fn console_edit(&mut self, v: &Version, edit: Value) -> Result<Snapshot> {
        // Never reinterpret a typed pin request as an audio-only edit.
        let required = match edit["op"].as_str() {
            Some(
                op @ ("console.pin_wire"
                | "console.pin_map"
                | "console.instrument"
                | "console.soundfont"
                | "console.midi_filter"
                | "console.midi_chase"
                | "console.scene_link"
                | "console.patch_bank"
                | "console.pin_memory"
                | "console.pin_ports"
                | "console.strict_io"
                | "console.output_count"
                | "console.pan_bypass"
                | "console.send_link"
                | "console.send_external"
                | "device.send_pair"
                | "device.create_pair"
                | "console.io_add"
                | "console.io_level"
                | "console.io_remove"
                | "device.io_patch"
                | "console.port_insert"
                | "console.port_remove"
                | "device.insert_pair"
                | "device.insert_measure"
                | "device.insert_enable"
                | "console.pin_mix"
                | "device.pin_patch"
                | "device.input_bank_checked"
                | "device.bundle"
                | "device.forget"),
            ) => Some(op),
            Some("console.create_at") if edit["instrument"] == "octet" => {
                Some("console.create_octet")
            }
            _ => None,
        };
        if let Some(op) = required
            && !self.hello().ops.iter().any(|name| name == op)
        {
            return Err(Error::Rejected {
                code: match op {
                    "console.midi_filter" | "console.midi_chase" | "console.scene_link" => {
                        "unsupported_midi_event"
                    }
                    "console.soundfont" => "missing_fluidsynth",
                    _ => "unsupported_pin_map",
                }
                .into(),
                version: self.version.clone(),
            });
        }
        self.state(Some(v), "console.edit", &[edit])
    }
    pub fn review_read(&mut self, v: &Version) -> Result<Option<Vec<(String, String)>>> {
        if !self.hello().ops.iter().any(|op| op == "review.read") {
            return Ok(None);
        }
        self.call(Some(v), "review.read", &[])
    }
    pub fn review_edit(&mut self, v: &Version, note: Value) -> Result<Snapshot> {
        self.state(Some(v), "review.edit", &[note])
    }
    pub fn cue_push(&mut self, v: &Version, at: usize, data: String) -> Result<usize> {
        self.call(Some(v), "cue.push", &[json!({"at":at,"data":data})])
    }
    pub fn cue_edit(&mut self, v: &Version, params: Value) -> Result<Snapshot> {
        self.state(Some(v), "cue.edit", &[params])
    }
    pub fn music_edit(&mut self, v: &Version, edit: Value) -> Result<Snapshot> {
        let required = match (edit["op"].as_str(), edit["mode"].as_str()) {
            (Some("transport.record_mode"), Some("replace")) => Some("transport.midi_replace"),
            (Some("music.notes"), Some("insert")) => Some("music.note_insert"),
            _ => None,
        };
        if let Some(cap) = required
            && !self.hello().ops.iter().any(|op| op == cap)
        {
            return Err(Error::Rejected {
                code: "unsupported_midi_event".into(),
                version: self.version.clone(),
            });
        }
        if let Some(
            op @ ("location.midi_scene"
            | "music.expression"
            | "music.note_mode"
            | "music.crop"
            | "music.tuning"
            | "music.interpolation"
            | "music.pattern_store"
            | "music.sequence"
            | "music.program"
            | "music.mpe"
            | "music.mpe_quantize"),
        ) = edit["op"].as_str()
            && !self.hello().ops.iter().any(|name| name == op)
        {
            return Err(Error::Rejected {
                code: "unsupported_midi_event".into(),
                version: self.version.clone(),
            });
        }
        self.state(Some(v), "music.edit", &[edit])
    }
    pub fn scene(&mut self, v: &Version, index: i32) -> Result<Snapshot> {
        self.state(Some(v), "music.scene", &[json!(index)])
    }
    pub fn live_ports(&mut self) -> Result<LivePorts> {
        self.call(None, "live.ports", &[])
    }
    /// Ephemeral local hardware preference. Pass port names, never a stale device index.
    pub fn live_output(&mut self, pair: &[String; 2]) -> Result<LivePorts> {
        self.call(None, "live.output", &[json!(pair[0]), json!(pair[1])])
    }
    /// Only valid after an explicit local recording request.
    pub fn record(&mut self, v: &Version, port: &str, residual: u32) -> Result<Snapshot> {
        self.state(Some(v), "take.start", &[json!(port), json!(residual)])
    }
    /// Same local-only boundary as record(). An explicit missing target must fail.
    pub fn record_on(
        &mut self,
        v: &Version,
        port: &str,
        track: &str,
        residual: u32,
    ) -> Result<Snapshot> {
        self.state(
            Some(v),
            "take.start",
            &[json!({"input":port,"track":track}), json!(residual)],
        )
    }
    /// Local owner only. A lead never means that a script may arm a track.
    pub fn record_with_lead(
        &mut self,
        v: &Version,
        port: &str,
        track: Option<&str>,
        lead: &str,
        residual: u32,
    ) -> Result<Snapshot> {
        self.state(
            Some(v),
            "take.start",
            &[
                json!({"input":port,"track":track.unwrap_or_default(),"lead":lead}),
                json!(residual),
            ],
        )
    }

    /// Local record gesture only. Pass no track to create a fresh mono route.
    pub fn record_cycles(
        &mut self,
        v: &Version,
        port: &str,
        track: Option<&str>,
        residual: u32,
    ) -> Result<Snapshot> {
        self.state(
            Some(v),
            "take.start",
            &[
                json!({"input":port,"track":track.unwrap_or_default(),"loop":true}),
                json!(residual),
            ],
        )
    }

    /// Local owner only. The key names an immutable document in this locked copy.
    pub fn sync_film(&mut self, v: &Version, key: &str) -> Result<Snapshot> {
        self.state(Some(v), "film.sync", &[json!(key)])
    }
    /// Discard just the currently armed take, explicitly from the local UI.
    pub fn abort_record(&mut self) -> Result<Snapshot> {
        self.state(None, "take.abort", &[])
    }
    pub fn finish_record(&mut self) -> Result<Snapshot> {
        self.state(None, "take.finish", &[])
    }

    pub fn editor_status(&mut self, route: &str, slot: &str) -> Result<LiveMeter> {
        self.editor_stream(route, slot, false)
    }
    pub fn editor_streams(&mut self, watches: &[(String, String, bool)]) -> Result<LiveMeter> {
        if watches.len() > 1 && self.hello().ops.iter().any(|op| op == "console.ui_views") {
            self.call(None, "console.ui_views", &[json!(watches)])
        } else if let Some((route, slot, graphs)) = watches.last() {
            self.editor_stream(route, slot, *graphs)
        } else {
            self.live_status()
        }
    }
    pub fn editor_stream(&mut self, route: &str, slot: &str, graphs: bool) -> Result<LiveMeter> {
        if graphs && self.hello().ops.iter().any(|op| op == "console.ui_atoms") {
            self.call(None, "console.ui_atoms", &[json!([route, slot])])
        } else if self.hello().ops.iter().any(|op| op == "console.ui_status") {
            self.call(None, "console.ui_status", &[json!([route, slot])])
        } else {
            self.live_status()
        }
    }
    pub fn meter_preferences(&mut self, data: Value) -> Result<bool> {
        if self
            .hello()
            .ops
            .iter()
            .any(|op| op == "console.meter_preferences")
        {
            self.call(None, "console.meter_preferences", &[data])
        } else {
            Ok(false)
        }
    }
    pub fn piano_audition(&mut self, v: &Version, data: Value) -> Result<bool> {
        if !self.hello().ops.iter().any(|op| op == "music.audition") {
            return Err(Error::Rejected {
                code: "unsupported_note_mode".into(),
                version: self.version.clone(),
            });
        }
        self.call(Some(v), "music.audition", &[data])
    }
    pub fn musical_keys(&mut self, data: Value) -> Result<bool> {
        self.call(None, "music.keys", &[data])
    }
    pub fn midi_journal(&mut self, data: Value) -> Result<Value> {
        self.call(None, "music.trace", &[data])
    }
    pub fn recorder_levels(&mut self, reset: Option<bool>) -> Result<Value> {
        if self
            .hello()
            .ops
            .iter()
            .any(|op| op == "console.input_levels")
        {
            self.call(None, "console.input_levels", &[serde_json::json!(reset)])
        } else {
            Ok(Value::Null)
        }
    }
    pub fn plugin_response(&mut self, data: Value) -> Result<Value> {
        if self.hello().ops.iter().any(|op| op == "console.response") {
            self.call(None, "console.response", &[data])
        } else {
            Ok(Value::Null)
        }
    }
    pub fn plugin_load(&mut self, data: Value) -> Result<Value> {
        if self.hello().ops.iter().any(|op| op == "console.load") {
            self.call(None, "console.load", &[data])
        } else {
            Ok(Value::Null)
        }
    }
    pub fn spectrum(&mut self, data: Value) -> Result<bool> {
        if self.hello().ops.iter().any(|op| op == "console.spectrum") {
            self.call(None, "console.spectrum", &[data])
        } else {
            Ok(false)
        }
    }
    pub fn live_status(&mut self) -> Result<LiveMeter> {
        self.call(None, "transport.status", &[])
    }
    pub fn transport(&mut self) -> Result<Transport> {
        self.call(None, "transport.status", &[])
    }

    /// Seek only when stopped. Session auto-play never implicitly starts playback.
    pub fn seek(&mut self, v: &Version, sample: i64) -> Result<Transport> {
        self.call(Some(v), "transport.seek", &[json!(sample)])
    }

    pub fn control(&mut self, v: &Version, action: serde_json::Value) -> Result<Transport> {
        self.call(Some(v), "transport.control", &[action])
    }

    pub fn play(&mut self, v: &Version) -> Result<Transport> {
        self.call(Some(v), "transport.play", &[])
    }

    pub fn stop(&mut self) -> Result<Transport> {
        self.call(None, "transport.stop", &[])
    }

    /// Absolute, linear gain for one track. Group propagation and writing automation are disabled.
    pub fn set_gain(&mut self, v: &Version, track: &str, gain: f64) -> Result<Snapshot> {
        self.state(Some(v), "mixer.gain", &[json!(track), json!(gain)])
    }

    pub fn set_mute(&mut self, v: &Version, track: &str, muted: bool) -> Result<Snapshot> {
        self.state(Some(v), "mixer.mute", &[json!(track), json!(muted)])
    }
    pub fn set_auto_play(&mut self, v: &Version, enabled: bool) -> Result<Snapshot> {
        self.state(Some(v), "transport.auto_play", &[json!(enabled)])
    }

    pub fn undo_gain(&mut self, v: &Version) -> Result<Snapshot> {
        self.state(Some(v), "mixer.undo", &[])
    }

    pub fn redo_gain(&mut self, v: &Version) -> Result<Snapshot> {
        self.state(Some(v), "mixer.redo", &[])
    }

    pub fn branch(&mut self, v: &Version, name: &str, activate: bool) -> Result<Snapshot> {
        self.state(Some(v), "session.branch", &[json!(name), json!(activate)])
    }

    pub fn save(&mut self, v: &Version) -> Result<Snapshot> {
        self.state(Some(v), "session.save", &[])
    }

    /// Stops and closes the copy. A live take is finalized before shutdown.
    pub fn close(mut self) -> Result<()> {
        if !self.call::<bool>(None, "session.close", &[])? {
            return Err(Error::Protocol);
        }
        self.shutdown(Duration::from_secs(5))
    }

    fn shutdown(&mut self, grace: Duration) -> Result<()> {
        if self.tx.take().is_none() {
            return Ok(());
        }
        let deadline = Instant::now() + grace;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(Error::Closed)
                };
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                self.child.wait()?;
                return Err(Error::Timeout);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Closing the request channel closes stdin. The native EOF path stops before teardown.
        let _ = self.shutdown(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn port_effect_keeps_identity_and_gain_but_external_names_stay_local() {
        let local: PortEffect = serde_json::from_value(json!({
            "slot":"87", "channel":1, "input":true, "uri":"urn:ardour:a-eq","value":-6.,
            "connected":true,"ports":["Probe:out"],"hint":"Probe:out","local":"DAW Lab:IO/Pre"
        }))
        .unwrap();
        let exported = serde_json::to_value(&local).unwrap();
        for key in ["ports", "hint", "local"] {
            assert!(exported.get(key).is_none());
        }
        let mut reopened: PortEffect = serde_json::from_value(exported).unwrap();
        reopened.connected = false;
        assert!(local.same_saved(&reopened));
        for other in [
            PortEffect {
                value: 0.,
                ..reopened.clone()
            },
            PortEffect {
                channel: 0,
                ..reopened.clone()
            },
            PortEffect {
                input: false,
                ..reopened.clone()
            },
            PortEffect {
                slot: "88".into(),
                ..reopened
            },
        ] {
            assert!(!local.same_saved(&other));
        }
    }

    #[test]
    fn native_gain_json_remains_exact_across_control_hops() {
        // Ardour 9.8 gain at 83.5/103 down the automation lane.
        let raw = r#"{"play":true,"step":false,"beats":false,"points":[[228960,0.1893203854560852,0.027238260954618454]]}"#;
        let lane: super::PluginLane = serde_json::from_str(raw).unwrap();
        let native = f64::from(0.027_238_261_f32);
        assert_eq!(native.to_bits(), lane.points[0].2.to_bits());
        let serialized = serde_json::to_string(&lane).unwrap();
        let again: super::PluginLane = serde_json::from_str(&serialized).unwrap();
        assert_eq!(native.to_bits(), again.points[0].2.to_bits());
    }

    use super::*;

    #[test]
    fn copy_is_independent_and_rejects_recovery() -> io::Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path();
        let dir = root.join("Проект");
        fs::create_dir_all(dir.join("interchange"))?;
        let source = dir.join("Мой снимок.ardour");
        fs::write(&source, b"source")?;
        assert!(copy_session(&source, &dir).is_err());
        let copy = copy_session(&source, root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private_root = copy.parent().unwrap().parent().unwrap();
            assert_eq!(private_root.metadata()?.permissions().mode() & 0o077, 0);
        }
        fs::write(copy, b"copy")?;
        assert_eq!(fs::read(&source)?, b"source");
        fs::write(dir.join("take.pending"), b"")?;
        assert!(copy_session(&source, root).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn copy_rejects_links() -> io::Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path();
        let source = root.join("Base/Base.ardour");
        fs::create_dir_all(root.join("Base/interchange"))?;
        fs::write(&source, b"source")?;
        std::os::unix::fs::symlink(&source, source.with_extension("alias"))?;
        assert!(copy_session(&source, root).is_err());
        Ok(())
    }

    #[test]
    fn rejects_torn_and_oversized_replies() {
        let mut torn =
            &br#"{"v":1,"id":1,"version":{"instance":"abc","revision":0},"result":true}"#[..];
        assert!(matches!(read_reply(&mut torn), Err(Error::Protocol)));
        let oversized = vec![b' '; MAX_REPLY as usize + 64];
        let mut input = &oversized[..];
        assert!(matches!(read_reply(&mut input), Err(Error::Protocol)));
        assert_eq!(input.len(), 63);
    }

    #[test]
    fn detector_ports_are_local_but_internal_wiring_is_verified() {
        let active: PinLayout = serde_json::from_value(json!({
            "manual":false,"strict":false,"sidechain":true,"sc":[[]],"keys":[[]],
            "sinks":[["Audio",false],["Detector",true]],"sources":["Out"],
            "incoming":[[0,1]],"outgoing":[[0]],"thru":[null],
            "external_count":[1],"external_sc":[["Probe:out"]],"sc_hints":[[]]
        }))
        .unwrap();
        let exported = serde_json::to_value(&active).unwrap();
        assert_eq!(exported["external_count"], json!([1]));
        assert!(!exported.to_string().contains("Probe:out"));
        let mut offline = active.clone();
        offline.external_count[0] = 0;
        offline.sc_hints[0] = std::mem::take(&mut offline.external_sc[0]);
        assert!(PinLayout::same_saved(Some(&active), Some(&offline)));
        assert!(!PinLayout::same_saved(Some(&active), None));
        offline.sc[0].push(("55".into(), 0));
        assert!(!PinLayout::same_saved(Some(&active), Some(&offline)));
        offline.sc[0].clear();
        offline.audio.incoming[0][1] = None;
        assert!(!PinLayout::same_saved(Some(&active), Some(&offline)));
    }

    #[test]
    fn old_audio_layout_and_typed_instrument_roundtrip() {
        let mut map = json!({"manual":false,"strict":false,"sidechain":false,"sc":[],"keys":[],
            "sinks":[],"sources":["L","R"],"incoming":[[]],"outgoing":[[1,0]],"thru":[null,null]});
        let old: PinLayout = serde_json::from_value(map.clone()).unwrap();
        assert!(old.midi.is_none());
        assert_eq!(serde_json::to_value(old).unwrap(), map);
        map["type"] = json!("audio");
        map["midi"] = json!({"type":"midi","bypass":true,"sidechains":0,"sinks":[["MIDI",false]],
            "sources":[],"incoming":[[0]],"outgoing":[[]],"thru":[null]});
        let new: PinLayout = serde_json::from_value(map.clone()).unwrap();
        assert_eq!(new.outgoing[0], [Some(1), Some(0)]);
        assert_eq!(new.midi.as_ref().unwrap().incoming[0], [Some(0)]);
        assert_eq!(serde_json::to_value(new).unwrap(), map);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn incompatible_handshake_and_dead_host() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let work = tempfile::tempdir()?;
        let root = work.path();
        let host = root.join("mock");
        let copy = root.join("Base.ardour");
        fs::write(&copy, b"")?;
        fs::write(root.join(MARKER), "Base.ardour")?;
        for version in [2, 1] {
            let script = format!(
                r#"#!/bin/sh
read -r hello
echo '{{"v":{version},"id":0,"version":{{"instance":"mock","revision":0}},"result":{{"minor":0,"pid":'$$',"build":"mock","unit":"samples","backend":"Dummy","ops":{}}}}}'
if read -r open; then
    touch "$1.opened"
    echo '{{"v":1,"id":1,"version":{{"instance":"mock","revision":0}},"result":true}}'
fi
"#,
                json!(OPS)
            );
            fs::write(&host, script)?;
            fs::set_permissions(&host, fs::Permissions::from_mode(0o700))?;
            if version == 2 {
                assert!(matches!(Engine::open(&host, &copy), Err(Error::Protocol)));
                assert!(!root.join("Base.ardour.opened").exists());
            } else {
                let mut e = Engine::open(&host, &copy)?;
                let v = e.version.clone();
                for edit in [
                    json!({"op":"console.pin_map"}),
                    json!({"op":"console.pin_wire"}),
                    json!({"op":"console.instrument"}),
                    json!({"op":"console.patch_bank"}),
                    json!({"op":"console.pin_mix"}),
                    json!({"op":"console.pin_ports"}),
                    json!({"op":"console.strict_io"}),
                    json!({"op":"console.output_count"}),
                    json!({"op":"console.pan_bypass"}),
                    json!({"op":"console.send_link"}),
                    json!({"op":"console.send_external"}),
                    json!({"op":"device.send_pair"}),
                    json!({"op":"device.create_pair"}),
                    json!({"op":"console.io_add"}),
                    json!({"op":"console.io_level"}),
                    json!({"op":"console.io_remove"}),
                    json!({"op":"device.io_patch"}),
                    json!({"op":"console.port_insert"}),
                    json!({"op":"console.port_remove"}),
                    json!({"op":"device.insert_pair"}),
                    json!({"op":"device.insert_measure"}),
                    json!({"op":"device.insert_enable"}),
                    json!({"op":"console.pin_memory"}),
                    json!({"op":"device.pin_patch"}),
                    json!({"op":"device.input_bank_checked"}),
                    json!({"op":"device.bundle"}),
                    json!({"op":"device.forget"}),
                    json!({"op":"console.create_at","instrument":"octet"}),
                ] {
                    assert!(matches!(e.console_edit(&v,edit),
                        Err(Error::Rejected { code, version }) if code == "unsupported_pin_map" && version == v));
                    assert_eq!(e.next, 2);
                }
                assert!(
                    matches!(e.console_edit(&v,json!({"op":"console.soundfont"})),
                    Err(Error::Rejected { code, version }) if code == "missing_fluidsynth" && version == v)
                );
                assert_eq!(e.next, 2);
                for op in [
                    "console.midi_filter",
                    "console.midi_chase",
                    "console.scene_link",
                ] {
                    assert!(matches!(e.console_edit(&v,json!({"op":op})),
                        Err(Error::Rejected { code, version }) if code == "unsupported_midi_event" && version == v));
                    assert_eq!(e.next, 2);
                }
                assert!(
                    matches!(e.music_edit(&v,json!({"op":"music.notes","mode":"insert"})),
                    Err(Error::Rejected { code, version }) if code == "unsupported_midi_event" && version == v)
                );
                assert_eq!(e.next, 2);
                for op in [
                    "location.midi_scene",
                    "music.expression",
                    "music.note_mode",
                    "music.crop",
                    "music.tuning",
                    "music.interpolation",
                    "music.pattern_store",
                    "music.sequence",
                    "music.program",
                    "music.mpe",
                    "music.mpe_quantize",
                ] {
                    assert!(matches!(e.music_edit(&v,json!({"op":op})),
                        Err(Error::Rejected { code, version }) if code == "unsupported_midi_event" && version == v));
                    assert_eq!(e.next, 2);
                }
                assert!(e.snapshot().is_err());
                assert!(matches!(e.stop(), Err(Error::Closed)));
                assert!(root.join("Base.ardour.opened").exists());
            }
        }
        Ok(())
    }
}
