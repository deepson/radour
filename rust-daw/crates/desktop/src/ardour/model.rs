// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved Ardour 7003 audio playlists. Never serialize a lossy model back over
//! a session. Only patch the numeric attributes of explicitly edited regions.
pub(crate) mod playlist;
mod xruns;
use daw_lab_audio::media::Result;
use roxmltree::{Document, Node};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
pub(crate) use xruns::CaptureMarks;

// A compact 15k-region session grows from 3 MiB to ~74 MiB when Ardour
// writes the full set of default region curves after the first take.
const MAX_XML_MIB: u64 = 128;
const MAX_XML: u64 = MAX_XML_MIB * 1024 * 1024;
type Span = Range<usize>;

#[derive(Clone, Debug)]
pub struct Source {
    pub file: PathBuf,
    pub channel: u16,
    pub gain: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct State {
    pub ticks: u64,
    pub gain: f32,
    pub muted: bool,
}

#[derive(Clone, Debug)]
pub struct Region {
    pub id: String,
    pub name: String,
    pub offset: u64,
    pub frames: u64,
    pub channels: Vec<Source>,
    pub state: State,
    pub locked: bool,
    duration_ticks: u64,
    position_locked: bool,
    original: State,
    length: Span,
    gain: Option<Span>,
    mute: Option<Span>,
}

#[derive(Clone)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub color: u32,
    pub hidden: bool,
    pub muted: bool,
    pub regions: Range<usize>,
    order: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    Gain(i32),
    Nudge(i32), // signed milliseconds
    Mute(bool),
}

#[derive(Clone)]
pub struct Session {
    pub name: String,
    pub rate: u32,
    pub tracks: Vec<Track>,
    pub regions: Vec<Region>,
    sources: HashMap<String, Source>,
    source_xruns: HashMap<String, CaptureMarks>,
    audio_dir: PathBuf,
    pub recovery: bool,
    pub file: PathBuf,
    pub(super) clock: u64,
    pub(super) xml: Arc<String>,
    pub(super) route_heights: HashMap<String, u16>,
    pub(super) stacked_routes: HashSet<String>,
    undo: Vec<(usize, State)>,
    redo: Vec<(usize, State)>,
    saved: Vec<State>,
}

fn attr<'a>(n: Node<'a, '_>, key: &str) -> Result<&'a str> {
    n.attribute(key).ok_or_else(|| {
        crate::i18n::message(
            "Нет атрибута {} / {key}",
            &[
                format_args!("{}", n.tag_name().name()),
                format_args!("{key}"),
            ],
        )
        .into()
    })
}
fn child<'a, 'b>(n: Node<'a, 'b>, tag: &str) -> Result<Node<'a, 'b>> {
    n.children()
        .find(|c| c.has_tag_name(tag))
        .ok_or_else(|| crate::i18n::message("Нет секции {tag}", &[format_args!("{tag}")]).into())
}
fn yes(n: Node<'_, '_>, key: &str) -> bool {
    matches!(n.attribute(key), Some("1" | "yes" | "true"))
}
fn ticks(s: &str) -> Result<u64> {
    let t = s
        .strip_prefix('a')
        .ok_or(crate::tr("Нужна звуковая шкала времени Ardour"))?
        .parse::<u64>()?;
    if t > i64::MAX as u64 {
        return Err(crate::tr("Позиция вне шкалы Ardour").into());
    }
    Ok(t)
}
// libs/temporal/temporal/superclock.h, superclock_to_samples (floor).
fn samples(t: u64, clock: u64, rate: u32) -> u64 {
    ((t as u128 * rate as u128) / clock as u128) as u64
}
fn regular(p: &Path) -> Result<()> {
    if !p.symlink_metadata()?.is_file() {
        return Err(crate::i18n::message(
            "Ожидался обычный файл {}",
            &[format_args!("{}", p.display())],
        )
        .into());
    }
    Ok(())
}
fn directory(p: &Path) -> Result<()> {
    if !p.symlink_metadata()?.is_dir() {
        return Err(crate::i18n::message(
            "Ожидалась папка без ссылок {}",
            &[format_args!("{}", p.display())],
        )
        .into());
    }
    Ok(())
}
fn recovery_pending(root: &Path) -> Result<bool> {
    for entry in fs::read_dir(root)? {
        if matches!(
            entry?.path().extension().and_then(|s| s.to_str()),
            Some("pending" | "reclog")
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}
fn read_xml(p: &Path) -> Result<String> {
    regular(p)?;
    let file = fs::File::open(p)?;
    let len = file.metadata()?.len();
    let too_large = || {
        crate::i18n::message(
            "XML сессии больше {MAX_XML_MIB} МиБ",
            &[format_args!("{MAX_XML_MIB}")],
        )
    };
    if len > MAX_XML {
        return Err(too_large().into());
    }
    let mut xml = String::with_capacity(len as usize + 64);
    file.take(MAX_XML + 1).read_to_string(&mut xml)?;
    if xml.len() as u64 > MAX_XML {
        return Err(too_large().into());
    }
    // roxmltree estimates allocation sizes using these two byte counts.
    // Bound the additional budget for expanded snapshots before parsing.
    if xml.len() > 64 * 1024 * 1024
        && (xml.bytes().filter(|&b| b == b'<').count() > 2 * 1024 * 1024
            || xml.bytes().filter(|&b| b == b'=').count() > 4 * 1024 * 1024)
    {
        return Err(crate::tr("Слишком сложная структура XML большой сессии").into());
    }
    Ok(xml)
}

// Avoid allocating and decoding another session-sized buffer at each
// preflight, especially when publishing normalized renders or copies.
fn matches_snapshot(path: &Path, snapshot: &[u8]) -> Result<bool> {
    regular(path)?;
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() != snapshot.len() as u64 {
        return Ok(false);
    }
    let mut buf = [0; 32 * 1024];
    for expected in snapshot.chunks(buf.len()) {
        let block = &mut buf[..expected.len()];
        file.read_exact(block)?;
        if block != expected {
            return Ok(false);
        }
    }
    Ok(file.read(&mut buf[..1])? == 0)
}
fn gain(s: &str) -> Result<f32> {
    let g = s.parse::<f32>()?;
    if !g.is_finite() || g.abs() > 128. {
        return Err(crate::tr("Некорректный коэффициент усиления").into());
    }
    Ok(g)
}

impl Session {
    pub fn open(path: &Path) -> Result<Self> {
        Self::read_session(path, false)
    }
    pub fn read_session(path: &Path, allow_empty: bool) -> Result<Self> {
        if path.extension().is_none_or(|x| x != "ardour") {
            return Err(crate::tr("Выберите сохранённый файл .ardour").into());
        }
        regular(path)?;
        let file = path.canonicalize()?;
        let root = file.parent().ok_or(crate::tr("Нет каталога сессии"))?;
        let interchange = root.join("interchange");
        directory(&interchange)?;
        let mut media = None;
        for entry in fs::read_dir(&interchange)? {
            let entry = entry?;
            if !entry.file_name().to_string_lossy().starts_with('.')
                && entry.file_type()?.is_dir()
                && media.replace(entry.path()).is_some()
            {
                return Err(crate::tr("Несколько каталогов interchange").into());
            }
        }
        let media = media.ok_or(crate::tr("Нет interchange для сессии"))?;
        let recovery = recovery_pending(root)?;
        let xml = Arc::new(read_xml(&file)?);
        let doc = Document::parse(&xml)?;
        let session = doc.root_element();
        if !session.has_tag_name("Session") || attr(session, "version")? != "7003" {
            return Err(crate::tr("Ожидается сессия Ardour версии формата 7003").into());
        }
        let rate = attr(session, "sample-rate")?.parse()?;
        let clock = attr(child(session, "TempoMap")?, "superclocks-per-second")?.parse()?;
        if !(8000..=384000).contains(&rate) || !(rate as u64..=u32::MAX as u64).contains(&clock) {
            return Err(crate::tr("Недопустимая шкала времени").into());
        }
        for option in child(session, "Config")?
            .children()
            .filter(|n| n.has_tag_name("Option"))
        {
            if matches!(
                option.attribute("name"),
                Some("raid-path" | "audio-search-path" | "midi-search-path")
            ) && option.attribute("value").is_some_and(|v| !v.is_empty())
            {
                return Err(
                    crate::tr("Сначала соберите внешние медиа в папку сессии в Ardour").into(),
                );
            }
        }
        let mut sources = HashMap::new();
        let mut source_xruns = HashMap::new();
        for src in child(session, "Sources")?
            .children()
            .filter(|n| n.has_tag_name("Source"))
        {
            let name = attr(src, "name")?;
            if Path::new(name).file_name() != Some(name.as_ref()) || name.contains(['\\', '/']) {
                return Err(crate::tr("Внешний источник. Сначала соберите файлы в Ardour").into());
            }
            let folder = media.join(match attr(src, "type")? {
                "audio" => "audiofiles",
                "midi" => "midifiles",
                _ => return Err(crate::tr("Неподдерживаемый тип источника").into()),
            });
            directory(&folder)?;
            let path = folder.join(name);
            regular(&path)?;
            if src.attribute("type") == Some("audio") {
                let s = Source {
                    file: path,
                    channel: src.attribute("channel").unwrap_or("0").parse()?,
                    gain: gain(src.attribute("gain").unwrap_or("1"))?,
                };
                let id = attr(src, "id")?;
                if let Some(text) = src
                    .children()
                    .find(|n| n.has_tag_name("xruns"))
                    .and_then(|n| n.text())
                {
                    let marks = CaptureMarks::read(text);
                    if !marks.is_empty() {
                        source_xruns.insert(id.to_owned(), marks);
                    }
                }
                if sources.insert(id, s).is_some() {
                    return Err(crate::tr("Повтор ID источника").into());
                }
            }
        }
        let mut lists = HashMap::new();
        for node in child(session, "Playlists")?
            .children()
            .filter(|n| n.has_tag_name("Playlist"))
        {
            if lists.insert(attr(node, "id")?, node).is_some() {
                return Err(crate::tr("Повтор ID плейлиста").into());
            }
        }
        let mut regions = vec![];
        let mut tracks = vec![];
        let mut ids = HashSet::new();
        for route in child(session, "Routes")?
            .children()
            .filter(|n| n.has_tag_name("Route"))
        {
            let Some(key) = route.attribute("audio-playlist") else {
                continue;
            };
            let playlist = *lists
                .get(key)
                .ok_or(crate::tr("Отсутствует активный плейлист"))?;
            let info = child(route, "PresentationInfo")?;
            let start = regions.len();
            for node in playlist.children().filter(|n| n.has_tag_name("Region")) {
                if attr(node, "type")? != "audio" {
                    continue;
                }
                let id = attr(node, "id")?;
                if !ids.insert(id) {
                    return Err(crate::tr("Общий плейлист или повтор ID региона").into());
                }
                let val = node
                    .attribute_node("length")
                    .ok_or(crate::tr("Нет длины"))?;
                let (duration, pos) = val
                    .value()
                    .split_once('@')
                    .ok_or(crate::tr("Нет позиции региона"))?;
                let duration = ticks(duration)?;
                let position = ticks(pos)?;
                if duration > i64::MAX as u64 - position
                    || xml.get(val.range_value()) != Some(val.value())
                {
                    return Err(crate::tr("Недопустимая длина региона").into());
                }
                let count = attr(node, "channels")?.parse::<usize>()?;
                if !(1..=64).contains(&count) {
                    return Err(crate::tr("Некорректное число каналов").into());
                }
                let mut channels = vec![];
                for c in 0..count {
                    channels.push(
                        sources
                            .get(attr(node, &format!("source-{c}"))?)
                            .ok_or(crate::tr("Не найден источник региона"))?
                            .clone(),
                    );
                }
                let state = State {
                    ticks: position,
                    gain: gain(node.attribute("scale-amplitude").unwrap_or("1"))?,
                    muted: yes(node, "muted"),
                };
                let range = |key: &str| node.attribute_node(key).map(|a| a.range_value());
                regions.push(Region {
                    id: id.into(),
                    name: attr(node, "name")?.into(),
                    offset: samples(ticks(attr(node, "start")?)?, clock, rate),
                    frames: samples(duration, clock, rate),
                    channels,
                    state,
                    original: state,
                    length: val.range_value(),
                    gain: range("scale-amplitude"),
                    mute: range("muted"),
                    locked: yes(node, "locked") || yes(playlist, "frozen"),
                    duration_ticks: duration,
                    position_locked: yes(node, "position-locked") || yes(node, "video-locked"),
                });
            }
            tracks.push(Track {
                id: attr(route, "id")?.into(),
                name: attr(route, "name")?.into(),
                order: info.attribute("order").unwrap_or("0").parse()?,
                color: info
                    .attribute("color")
                    .unwrap_or("1669828607")
                    .parse::<u32>()?
                    >> 8,
                hidden: info
                    .attribute("flags")
                    .unwrap_or("")
                    .split(',')
                    .any(|x| x == "Hidden"),
                muted: route.attribute("active") == Some("0")
                    || route.children().any(|n| {
                        n.has_tag_name("Controllable")
                            && n.attribute("name") == Some("mute")
                            && yes(n, "value")
                    }),
                regions: start..regions.len(),
            });
        }
        tracks.sort_by_key(|t| t.order);
        if !allow_empty && regions.is_empty() {
            return Err(crate::tr("Нет аудиорегионов в активных плейлистах").into());
        }
        let name = attr(session, "name")?.into();
        let saved = regions.iter().map(|r| r.state).collect();
        Ok(Self {
            name,
            file,
            rate,
            clock,
            tracks,
            regions,
            source_xruns,
            audio_dir: media.join("audiofiles"),
            sources: sources
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
            stacked_routes: session
                .descendants()
                .filter(|n| n.has_tag_name("GUIObjectState"))
                .flat_map(|gui| gui.children().filter(|n| n.has_tag_name("Object")))
                .filter(|obj| obj.attribute("layer-display") == Some("Stacked"))
                .filter_map(|obj| Some(obj.attribute("id")?.strip_prefix("rtav ")?.to_owned()))
                .collect(),
            route_heights: session
                .descendants()
                .filter(|n| n.has_tag_name("GUIObjectState"))
                .flat_map(|gui| gui.children().filter(|n| n.has_tag_name("Object")))
                .filter_map(|obj| {
                    Some((
                        obj.attribute("id")?.strip_prefix("rtav ")?.to_owned(),
                        obj.attribute("height")?.parse().ok()?,
                    ))
                })
                .collect(),
            xml,
            recovery,
            saved,
            undo: vec![],
            redo: vec![],
        })
    }
    // Reflect the owner's current playlists without writing an intermediate
    // session XML. This projection belongs only to the native live editor.
    pub(super) fn project_tracks(
        &mut self,
        audio: &[daw_control::engine::Track],
        strips: &[daw_control::engine::Strip],
    ) {
        let ids: HashSet<_> = audio
            .iter()
            .filter(|t| t.audio)
            .map(|t| t.id.as_str())
            .collect();
        self.tracks = strips
            .iter()
            .filter(|s| ids.contains(s.id.as_str()))
            .map(|s| Track {
                id: s.id.clone(),
                name: s.name.clone(),
                order: s.order,
                color: s.color,
                hidden: s.hidden,
                muted: s.mute,
                regions: 0..0,
            })
            .collect();
    }
    // Resolve only owned, freshly rendered files, without forcing a session
    // save during an edit. Filter::make_new_sources creates mono files.
    pub(super) fn rendered_sources(&mut self, rendered: &HashMap<String, String>) -> Result<()> {
        for (id, name) in rendered {
            if self.sources.contains_key(id) {
                continue;
            }
            if Path::new(name).file_name() != Some(name.as_ref()) || name.contains(['\\', '/']) {
                return Err(crate::tr("Некорректное имя обработанного источника").into());
            }
            directory(&self.audio_dir)?;
            let file = self.audio_dir.join(name);
            regular(&file)?;
            self.sources.insert(
                id.clone(),
                Source {
                    file,
                    channel: 0,
                    gain: 1.,
                },
            );
        }
        Ok(())
    }
    pub(super) fn reflect<'a>(
        &mut self,
        rows: &[daw_control::engine::AudioRegion],
        lookup: impl Fn(&str) -> Option<(&'a str, &'a [String], bool)>,
    ) -> Result<()> {
        let ticks = |n: i64| (n as u128 * self.clock as u128).div_ceil(self.rate as u128) as u64;
        let mut groups = HashMap::<&str, Vec<_>>::new();
        for r in rows {
            groups.entry(&r.track_id).or_default().push(r);
        }
        let mut regions = Vec::with_capacity(rows.len());
        let mut ranges = vec![];
        for track in &self.tracks {
            let from = regions.len();
            for row in groups.remove(track.id.as_str()).unwrap_or_default() {
                let (name, ids, locked) = lookup(&row.id).ok_or(crate::tr("Нет формы региона"))?;
                let channels = ids
                    .iter()
                    .map(|id| {
                        self.sources
                            .get(id)
                            .cloned()
                            .ok_or(crate::tr("Нет канала региона"))
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let state = State {
                    ticks: ticks(row.start),
                    gain: row.gain,
                    muted: row.muted,
                };
                regions.push(Region {
                    id: row.id.clone(),
                    name: name.into(),
                    offset: row.offset.try_into()?,
                    frames: row.length.try_into()?,
                    channels,
                    state,
                    locked,
                    duration_ticks: ticks(row.length),
                    position_locked: locked,
                    original: state,
                    length: 0..0,
                    gain: None,
                    mute: None,
                });
            }
            ranges.push(from..regions.len());
        }
        if regions.len() != rows.len() {
            return Err(crate::tr("Неизвестная дорожка").into());
        }
        for (t, r) in self.tracks.iter_mut().zip(ranges) {
            t.regions = r;
        }
        self.regions = regions;
        Ok(())
    }
    pub(super) fn capture_marks(&self, ids: &[String]) -> CaptureMarks {
        CaptureMarks::channels(&self.source_xruns, ids)
    }

    pub fn start(&self, r: &Region) -> u64 {
        samples(r.state.ticks, self.clock, self.rate)
    }
    pub fn dirty(&self) -> bool {
        self.regions
            .iter()
            .map(|r| r.state)
            .ne(self.saved.iter().copied())
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.regions.iter().map(|r| r.state).collect()
    }
    pub fn edit(&mut self, index: usize, change: Change) -> Result<()> {
        let r = self
            .regions
            .get_mut(index)
            .ok_or(crate::tr("Выберите регион"))?;
        if r.locked {
            return Err(crate::tr("Регион заблокирован").into());
        }
        let mut next = r.state;
        match change {
            Change::Gain(delta) if r.gain.is_some() && (-24..=24).contains(&delta) => {
                let g = next.gain * 10f32.powf(delta as f32 / 20.);
                if !(0.00001..=15.85).contains(&g.abs()) {
                    return Err(crate::tr("За пределами −100…+24 дБ").into());
                }
                next.gain = g
            }
            Change::Mute(m) if r.mute.is_some() => next.muted = m,
            Change::Nudge(ms) if !r.position_locked && (-60_000..=60_000).contains(&ms) => {
                let delta = (ms as i64 * self.clock as i64) / 1000;
                let t = next
                    .ticks
                    .checked_add_signed(delta)
                    .ok_or(crate::tr("До начала сессии"))?;
                if t > i64::MAX as u64 - r.duration_ticks {
                    return Err(crate::tr("Позиция за пределом редактирования").into());
                }
                next.ticks = t;
            }
            _ => return Err(crate::tr("Поле недоступно или значение вне диапазона").into()),
        }
        if next != r.state {
            self.undo.push((index, r.state));
            self.redo.clear();
            r.state = next;
        }
        Ok(())
    }
    pub fn history(&mut self, redo: bool) -> Option<usize> {
        let (src, dst) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let (index, state) = src.pop()?;
        dst.push((
            index,
            std::mem::replace(&mut self.regions[index].state, state),
        ));
        Some(index)
    }
    pub fn patched(&self) -> String {
        let mut changes = vec![];
        for r in &self.regions {
            if r.state.gain != r.original.gain {
                changes.push((r.gain.clone().unwrap(), r.state.gain.to_string()))
            }
            if r.state.muted != r.original.muted {
                changes.push((r.mute.clone().unwrap(), u8::from(r.state.muted).to_string()))
            }
            if r.state.ticks != r.original.ticks {
                let duration = self.xml[r.length.clone()].split_once('@').unwrap().0;
                changes.push((r.length.clone(), format!("{duration}@a{}", r.state.ticks)));
            }
        }
        changes.sort_by_key(|(span, _)| span.start);
        let mut result = String::with_capacity(self.xml.len());
        let mut at = 0;
        for (span, value) in changes {
            result.push_str(&self.xml[at..span.start]);
            result.push_str(&value);
            at = span.end;
        }
        result.push_str(&self.xml[at..]);
        result
    }
}

// A saved version is a fresh project under a private random directory. This is
// deliberately separate from engine::copy_session: no host admission marker,
// no auto-recovery, no GTK history that refers to an earlier edit graph.
fn copy_assets(from: &Path, to: &Path) -> Result<()> {
    directory(from)?;
    fs::create_dir(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        let src = item.path();
        let dst = to.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            copy_assets(&src, &dst)?;
            continue;
        }
        if !kind.is_file()
            || matches!(
                src.extension().and_then(|v| v.to_str()),
                Some("pending" | "reclog")
            )
        {
            return Err(
                crate::tr("В каталоге медиа ссылка, служебный или специальный файл").into(),
            );
        }
        let before = src.metadata()?;
        let n = fs::copy(&src, dst)?;
        if n != before.len() || src.metadata()?.modified()? != before.modified()? {
            return Err(crate::tr("Медиа изменились во время копирования").into());
        }
    }
    Ok(())
}

impl Session {
    pub fn same_file(&self, path: &Path) -> Result<bool> {
        matches_snapshot(path, self.xml.as_bytes())
    }
    pub fn save_copy(&self, parent: &Path) -> Result<PathBuf> {
        let root = self.file.parent().unwrap();
        let parent = parent.canonicalize()?;
        if parent.starts_with(root) {
            return Err(crate::tr("Папка экспорта внутри исходной сессии").into());
        }
        let unchanged = || -> Result<()> {
            if !self.same_file(&self.file)? {
                return Err(crate::tr("Исходный снимок изменился. Откройте его заново").into());
            }
            Ok(())
        };
        unchanged()?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let tmp = builder.prefix("gpui-").tempdir_in(parent)?;
        let dest = tmp
            .path()
            .join(root.file_name().ok_or(crate::tr("Недопустимый каталог"))?);
        fs::create_dir(&dest)?;
        for dir in ["interchange", "plugins", "externals"] {
            let path = root.join(dir);
            if path.try_exists()? {
                copy_assets(&path, &dest.join(dir))?
            }
        }
        let out = dest.join(self.file.file_name().unwrap());
        fs::write(&out, self.patched())?;
        let check = Self::open(&out)?;
        if self
            .regions
            .iter()
            .map(|r| (&r.id, r.state))
            .ne(check.regions.iter().map(|r| (&r.id, r.state)))
        {
            return Err(crate::tr("Проверка сохранённой сессии не прошла").into());
        }
        unchanged()?;
        let _ = tmp.keep();
        Ok(out)
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn preflight_checks_both_sides_of_each_buffer_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snap.ardour");
        let bytes = vec![b'X'; 65537];
        fs::write(&path, &bytes).unwrap();
        assert!(matches_snapshot(&path, &bytes).unwrap());
        for pos in [0, 32767, 32768, 65535, 65536] {
            let mut other = bytes.clone();
            other[pos] = b'Y';
            assert!(!matches_snapshot(&path, &other).unwrap());
        }
        assert!(!matches_snapshot(&path, &bytes[..65536]).unwrap());
        fs::write(&path, &bytes[..65536]).unwrap();
        assert!(!matches_snapshot(&path, &bytes).unwrap());
    }

    #[test]
    fn reject_oversize_sparse_xml_before_decoding() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_XML + 1).unwrap();
        assert!(
            read_xml(file.path())
                .unwrap_err()
                .to_string()
                .contains("128 МиБ")
        );
    }
}
