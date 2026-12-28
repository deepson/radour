// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved DAWLabSubtitles v1 and explicit sidecars. Echo the GTK fork's
//! editor_dubbing.cc / dub_navigation.h lead-in and role selection policy.
use super::{Arc, DawResult, PathBuf, Value, json};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use daw_cues::Cue;
use daw_lab_core::review::notes::CueMark;
use sha2::{Digest, Sha256};

fn fingerprint(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}
use std::collections::HashMap;

#[derive(Default, PartialEq, Clone)]
pub(crate) struct CueOptions {
    pub path: Option<PathBuf>,
    pub pattern: Option<String>,
    pub lead: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Settings {
    pub pattern: String,
    pub auto: bool,
    pub offset: i64,
    pub lead: u32,
    pub visible: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self::from(None, &CueOptions::default())
    }
}
impl Settings {
    fn from(node: Option<roxmltree::Node<'_, '_>>, opt: &CueOptions) -> Self {
        let attr = |k| node.and_then(|n| n.attribute(k));
        Self {
            pattern: opt
                .pattern
                .clone()
                .unwrap_or_else(|| attr("pattern").unwrap_or("").into()),
            auto: opt.pattern.is_none() && attr("match") != Some("0"),
            offset: attr("offset-ms")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or_default()
                .clamp(-86400000, 86400000),
            lead: opt
                .lead
                .or_else(|| attr("lead-ms").and_then(|v| v.parse().ok()))
                .unwrap_or(2000)
                .min(30000),
            visible: attr("visible") != Some("0"),
        }
    }
}

/// The result is a time range only. It never arms a track or enables punch.
#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Segment {
    Listen,
    Context,
    Loop,
    Punch,
}

#[derive(Clone)]
pub(super) struct Sheet {
    pub rows: Arc<[Cue]>,
    // Only the embedded working copy is editable. Never follow the source
    // path from session XML or write to an external subtitle file.
    embedded: Option<Arc<Vec<u8>>>,
    // Fingerprint once at import/load, never on a paint or a position update.
    origin: Option<Arc<str>>,
    settings: Arc<HashMap<String, Settings>>,
    pub scope: String,
    pub ids: Arc<[usize]>,
    pub selected: Option<usize>,
    pub lead: u32,
    through: Option<i64>,
    pub visible: bool,
    rate: i64,
    offset: i64,
    actors: Arc<Actors>,
    times: Arc<Times>,
    previous: Option<(Arc<Times>, Arc<[usize]>)>,
}

// A paint can reuse the opening token while every input to it still matches.
// The weak reference cannot keep obsolete cue strings alive. The Apply path
// and session owner always recompute the full token.
pub(super) struct EditSnapshot {
    rows: std::sync::Weak<[Cue]>,
    scope: String,
    index: usize,
    source: usize,
    instance: String,
    version: u64,
}

impl EditSnapshot {
    pub(super) fn unchanged(&self, sheet: &Sheet, n: usize, instance: &str, version: u64) -> bool {
        self.version == version
            && self.index == n
            && self.instance == instance
            && self.scope == sheet.scope
            && sheet.editable_source(n) == Some(self.source)
            && self.rows.ptr_eq(&Arc::downgrade(&sheet.rows))
    }
}

#[derive(PartialEq)]
struct Filter {
    pattern: String,
    role: String,
    offset: i64,
}

#[derive(Default)]
struct Times {
    filter: Option<Filter>,
    ends: Box<[i64]>,
}

// Keep one representative ordinal per distinct spelling, including the
// empty name for ^$. A text edit preserves actors and all source ordinals.
struct Actors {
    first: Vec<usize>,
    by_row: Vec<usize>,
    common: Vec<(String, usize)>,
}

impl Actors {
    fn new(rows: &[Cue]) -> Self {
        let mut names = HashMap::new();
        let mut first = Vec::new();
        let mut counts = Vec::new();
        let mut by_row = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let code = *names.entry(row.actor.as_str()).or_insert_with(|| {
                first.push(i);
                counts.push(0);
                first.len() - 1
            });
            counts[code] += 1;
            by_row.push(code);
        }

        // Prepare the same six shortcuts as the role panel, off the UI
        // thread. Sort ties by the original spelling, independent of hashing.
        let mut top: Vec<_> = names
            .into_iter()
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, code)| (std::cmp::Reverse(counts[code]), name))
            .collect();
        if top.len() > 6 {
            top.select_nth_unstable(6);
            top.truncate(6);
        }
        top.sort_unstable();
        let common = top
            .into_iter()
            .map(|(n, name)| (name.to_owned(), n.0))
            .collect();
        Self {
            first,
            by_row,
            common,
        }
    }

    fn matches(
        &self,
        rows: &[Cue],
        pattern: &str,
        role: &str,
        offset: i64,
    ) -> Result<Vec<usize>, String> {
        let mut mask = Vec::new();
        if !pattern.is_empty() {
            let names: Vec<_> = self.first.iter().map(|&i| rows[i].actor.as_str()).collect();
            mask.resize(names.len(), false);
            for code in daw_cues::filter(pattern, &names)? {
                mask[code] = true;
            }
        } else if !role.is_empty() {
            mask = self
                .first
                .iter()
                .map(|&i| rows[i].actor.trim().to_lowercase() == role)
                .collect();
            // An unmatched automatic name falls back to all speakers. An
            // explicit regex returning zero matches really means no rows.
            if !mask.contains(&true) {
                mask.clear();
            }
        }
        Ok((0..rows.len())
            .filter(|&i| (mask.is_empty() || mask[self.by_row[i]]) && rows[i].end_ms + offset > 0)
            .collect())
    }
}

// A long background cue can outlive an entire book of short lines. Visit
// actual intersections, not a prefix-max candidate range: both timeline
// layers apply their 1000-item drawing budget directly to this iterator.
struct Intersections<'a> {
    ends: &'a [i64],
    left: i64,
    rows: std::ops::Range<usize>,
}

impl Intersections<'_> {
    // Leaf i stores the end of row i in scope order. Walk up past expired
    // subtrees, then descend the nearest live sibling, preferring left for
    // iteration and right for the latest active row (GTK CueBook::active).
    fn seek(&self, i: usize, backwards: bool) -> Option<usize> {
        let base = self.ends.len() / 2;
        let side = usize::from(backwards);
        let mut node = base + i;
        while self.ends[node] <= self.left {
            while node > 1 && node % 2 != side {
                node /= 2;
            }
            if node == 1 {
                return None;
            }
            node ^= 1;
        }
        while node < base {
            node = node * 2 + side;
            if self.ends[node] <= self.left {
                node ^= 1;
            }
        }
        Some(node - base)
    }
}

impl Iterator for Intersections<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if !self.rows.is_empty() {
            self.rows.start = self.seek(self.rows.start, false).unwrap_or(self.rows.end);
        }
        self.rows.next()
    }
}

impl DoubleEndedIterator for Intersections<'_> {
    fn next_back(&mut self) -> Option<usize> {
        if !self.rows.is_empty() {
            self.rows.end = self.seek(self.rows.end - 1, true).map_or(0, |i| i + 1);
        }
        self.rows.next_back()
    }
}

impl Sheet {
    fn unfiltered(
        rows: Vec<Cue>,
        rate: i64,
        settings: Arc<HashMap<String, Settings>>,
    ) -> DawResult<Self> {
        if rows.len() > daw_cues::MAX_CUES {
            return Err(crate::i18n::message(
                "В списке больше {} реплик",
                &[format_args!("{}", daw_cues::MAX_CUES)],
            )
            .into());
        }
        Ok(Self {
            actors: Arc::new(Actors::new(&rows)),
            rows: rows.into(),
            embedded: None,
            origin: None,
            settings,
            scope: String::new(),
            ids: Arc::from([]),
            selected: None,
            lead: 0,
            through: None,
            visible: true,
            rate,
            offset: 0,
            times: Arc::default(),
            previous: None,
        })
    }

    pub(super) fn popular_actors(&self) -> &[(String, usize)] {
        &self.actors.common
    }

    pub fn load(xml: &str, rate: u32, options: &CueOptions) -> DawResult<Option<Self>> {
        let doc = roxmltree::Document::parse(xml)?;
        let saved = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name("Extra"))
            .and_then(|n| {
                n.children().find(|c| {
                    c.has_tag_name("DAWLabSubtitles") && c.attribute("version") == Some("1")
                })
            })
            .filter(|_| options.path.is_none());
        let mut settings = HashMap::from([(String::new(), Settings::from(saved, options))]);
        let mut raw = Vec::new();
        if let Some(path) = &options.path {
            use std::io::Read;
            let file = std::fs::File::open(path)?;
            if !file.metadata()?.is_file() {
                return Err(crate::tr("Укажите файл субтитров").into());
            }
            file.take(daw_cues::MAX_BYTES as u64 + 1)
                .read_to_end(&mut raw)?;
        } else if let Some(node) = saved {
            // Never reopen the source path from project XML.
            for child in node.children() {
                if child.has_tag_name("Chunk") {
                    let data = child.text().unwrap_or("").trim();
                    if data.len() > 262144 || data.is_empty() {
                        return Err(crate::tr("Повреждён фрагмент субтитров").into());
                    }
                    BASE64_STANDARD.decode_vec(data, &mut raw)?;
                    if raw.len() > daw_cues::MAX_BYTES {
                        return Err(crate::tr("Слишком большие субтитры").into());
                    }
                } else if child.has_tag_name("Track")
                    && let Some(id) = child.attribute("id").filter(|s| !s.is_empty())
                {
                    settings.insert(id.to_string(), Settings::from(Some(child), options));
                }
            }
        }
        if options.path.is_none() && raw.is_empty() {
            if options.pattern.is_some() && !doc.descendants().any(|n| n.has_tag_name("DAWLabFilm"))
            {
                return Err(crate::tr("Нет субтитров для фильтра роли").into());
            }
            return Ok(None);
        }
        let report = daw_cues::parse(&raw)?;
        if report.skipped != 0 {
            eprintln!("{}", report.warning());
        }
        let mut sheet = Self::unfiltered(report.cues, i64::from(rate), Arc::new(settings))?;
        if options.path.is_none() {
            sheet.origin = Some(
                saved
                    .and_then(|n| n.attribute("radour-origin"))
                    .map_or_else(|| Arc::from(fingerprint(&raw)), Arc::from),
            );
            sheet.embedded = Some(Arc::new(raw));
        }
        sheet.scope("", "")?;
        Ok(Some(sheet))
    }
    pub(super) fn conform(
        existing: Option<&Self>,
        captions: &Value,
        rate: u32,
        options: &CueOptions,
        name: &str,
    ) -> DawResult<Self> {
        let mut rows = Vec::new();
        for r in captions.as_array().ok_or(crate::tr("Нет дорожки реплик"))? {
            let start_ms = r["start_ms"].as_i64().ok_or("start_ms")?;
            let end_ms = r["end_ms"].as_i64().ok_or("end_ms")?;
            if end_ms > start_ms {
                rows.push(Cue {
                    start_ms,
                    end_ms,
                    actor: r["actor"].as_str().ok_or("actor")?.into(),
                    text: r["text"].as_str().ok_or("text")?.into(),
                });
            }
        }
        let settings = existing.map(|old| old.settings.clone()).unwrap_or_else(|| {
            Arc::new(HashMap::from([(
                String::new(),
                Settings::from(None, options),
            )]))
        });
        let mut result = Self::unfiltered(rows, i64::from(rate), settings)?;
        result.scope(existing.map_or("", |old| old.scope.as_str()), name)?;
        if let Some(old) = existing {
            result.lead = old.lead;
            result.visible = old.visible;
        }
        Ok(result)
    }
    pub fn scope(&mut self, id: &str, name: &str) -> DawResult<()> {
        let opt = self.settings.get(id).unwrap_or(&self.settings[""]);
        let role = if opt.pattern.is_empty() && opt.auto && !id.is_empty() {
            name.trim().to_lowercase()
        } else {
            String::new()
        };
        let filter = Filter {
            pattern: opt.pattern.clone(),
            role,
            offset: opt.offset,
        };
        // Reuse the current and previous filter on project/track toggles.
        // Keep a fresh ID allocation even on hits: pending menu actions use
        // Arc::ptr_eq to reject requests from an earlier scope.
        if self.times.filter.as_ref() == Some(&filter) {
            self.ids = self.ids.as_ref().into();
        } else {
            let (times, ids) = if let Some((times, ids)) = &self.previous
                && times.filter.as_ref() == Some(&filter)
            {
                (times.clone(), Arc::from(ids.as_ref()))
            } else {
                let ids = self.actors.matches(
                    &self.rows,
                    &filter.pattern,
                    &filter.role,
                    filter.offset,
                )?;
                let base = ids.len().next_power_of_two();
                let mut ends = vec![i64::MIN; 2 * base];
                for (i, &id) in ids.iter().enumerate() {
                    ends[base + i] = self.frame(self.rows[id].end_ms + filter.offset);
                }
                for node in (1..base).rev() {
                    ends[node] = ends[node * 2].max(ends[node * 2 + 1]);
                }
                let times = Times {
                    filter: Some(filter),
                    ends: ends.into_boxed_slice(),
                };
                (Arc::new(times), ids.into())
            };
            self.previous = Some((
                std::mem::replace(&mut self.times, times),
                std::mem::replace(&mut self.ids, ids),
            ));
        }
        self.offset = opt.offset;
        self.scope = id.to_string();
        self.lead = opt.lead;
        self.visible = opt.visible;
        self.selected = None;
        self.through = None;
        Ok(())
    }
    pub fn window(&self, start: i64, end: i64) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let last = if start < end {
            self.ids.partition_point(|&i| self.bounds_index(i).0 < end)
        } else {
            0
        };
        Intersections {
            ends: &self.times.ends,
            left: start,
            rows: 0..last,
        }
    }
    pub fn bounds(&self, i: usize) -> (i64, i64, i64) {
        self.bounds_index(self.ids[i])
    }
    pub fn target(&self, here: i64) -> Option<usize> {
        self.selected
            .or_else(|| self.window(here, here.saturating_add(1)).next_back())
            .or_else(|| self.choose(here, 1))
    }
    pub fn span(&self, i: usize, limit: i64, tail_ms: Option<u32>) -> Result<(i64, i64), String> {
        if i >= self.ids.len() {
            return Err(crate::tr("Нет такой реплики").into());
        }
        let (start, end, locate) = self.bounds(i);
        if start >= end || end > limit {
            return Err(crate::tr("Реплика выходит за границы сессии").into());
        }
        if let Some(tail) = tail_ms {
            if tail > 30000 {
                return Err(crate::tr("Отступ после реплики не более 30 с").into());
            }
            return Ok((
                locate,
                (end + (self.rate * i64::from(tail) + 500) / 1000).min(limit),
            ));
        }
        Ok((start, end))
    }
    pub fn anchor(&mut self, i: usize, through: Option<i64>) {
        self.selected = Some(i);
        self.through = through;
    }
    pub fn choose(&self, here: i64, step: i8) -> Option<usize> {
        if let Some(selected) = self.selected {
            let (_, end, seek) = self.bounds(selected);
            if step == 0 {
                return Some(selected);
            }
            if (seek..end).contains(&here)
                || self.through.is_some_and(|t| (seek..=t).contains(&here))
            {
                return selected
                    .checked_add_signed(isize::from(step))
                    .filter(|&i| i < self.ids.len());
            }
        }
        if step == 0 {
            return None;
        }
        let next = self.ids.partition_point(|&i| self.bounds_index(i).0 < here);
        if step < 0 {
            next.checked_sub(1)
        } else {
            (next < self.ids.len()).then_some(next)
        }
    }
    fn frame(&self, ms: i64) -> i64 {
        (ms.max(0) * self.rate + 500) / 1000
    }

    fn bounds_index(&self, idx: usize) -> (i64, i64, i64) {
        let r = &self.rows[idx];
        let start = r.start_ms + self.offset;
        (
            self.frame(start),
            self.frame(r.end_ms + self.offset),
            self.frame(start - i64::from(self.lead)),
        )
    }
    pub fn row(&self, i: usize) -> &Cue {
        &self.rows[self.ids[i]]
    }
    pub(super) fn editable_source(&self, n: usize) -> Option<usize> {
        self.embedded.as_ref()?;
        self.ids
            .get(n)
            .copied()
            .filter(|&source| source < self.rows.len())
    }
    pub(super) fn edit_snapshot(
        &self,
        n: usize,
        instance: &str,
        version: u64,
    ) -> Option<EditSnapshot> {
        Some(EditSnapshot {
            rows: Arc::downgrade(&self.rows),
            scope: self.scope.clone(),
            index: n,
            source: self.editable_source(n)?,
            instance: instance.to_owned(),
            version,
        })
    }
    pub(super) fn same_saved(&self, other: &Self, options: &CueOptions) -> bool {
        // Navigation, transient lead-in changes and ruler visibility live outside the document.
        // CLI overrides also shadow the saved settings of untouched tracks.
        self.rows == other.rows
            && self.origin == other.origin
            && self.rate == other.rate
            && (options.lead.is_some()
                || options.pattern.is_some()
                || self.settings == other.settings)
    }
    pub fn policy(&self, id: &str) -> Settings {
        let mut settings = self.settings.get(id).unwrap_or(&self.settings[""]).clone();
        if self.scope == id {
            settings.lead = self.lead;
            settings.visible = self.visible;
        }
        settings
    }
    pub(super) fn mark(&self, n: usize) -> Option<CueMark> {
        let origin = self.origin.as_deref()?;
        if origin.len() != 64
            || !origin
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return None;
        }
        let source = *self.ids.get(n)?;
        let r = self.rows.get(source)?;
        let bytes = serde_json::to_vec(&(origin, source, r.start_ms, r.end_ms, &r.actor)).ok()?;
        let mark = CueMark {
            source: source.try_into().ok()?,
            identity: fingerprint(&bytes)[..32].to_owned(),
            wording: fingerprint(r.text.as_bytes())[..32].to_owned(),
        };
        mark.valid().then_some(mark)
    }
    pub(super) fn marked(&self, mark: &CueMark) -> Option<(usize, bool)> {
        let index = self.ids.binary_search(&(mark.source as usize)).ok()?;
        let current = self.mark(index)?;
        (current.identity == mark.identity).then_some((index, current.wording != mark.wording))
    }

    // Distinguish even identical lines in one scope. The token must be
    // checked again by the session owner, not just when opening a dialog.
    pub fn token(&self, n: usize, instance: &str, version: u64) -> Option<String> {
        let source = self.editable_source(n)?;
        let row = &self.rows[source];
        let data = serde_json::to_vec(&(
            instance,
            version,
            &self.scope,
            n,
            source,
            row.start_ms,
            row.end_ms,
            &row.actor,
            &row.text,
        ))
        .ok()?;
        Some(format!("{:x}", Sha256::digest(data)))
    }
    pub fn page(&self, first: usize, instance: &str, version: u64) -> Value {
        let mut bytes = 0;
        let mut items = Vec::new();
        for n in (first..self.ids.len()).take(32) {
            let row = self.row(n);
            bytes += row.text.len() + row.actor.len();
            if !items.is_empty() && bytes > 192 * 1024 {
                break;
            }
            let (start, end, seek) = self.bounds(n);
            items.push(json!({"index":n,"token":self.token(n,instance,version),"start":start,"end":end,"locate":seek,"text":row.text,"actor":row.actor}));
        }
        json!({"total":self.ids.len(),"items":items,"track":self.scope,"lead_ms":self.lead,"selected":self.selected,"settings":self.policy(&self.scope),"override":!self.scope.is_empty() && self.settings.contains_key(&self.scope)})
    }
}

#[derive(Clone)]
pub(super) enum Change {
    Import(PathBuf),
    Configure(String, Settings),
    Replace {
        index: usize,
        token: String,
        text: String,
    },
}
pub(super) fn allowed(name: &str) -> bool {
    name.len() <= 256
        && !name.starts_with('.')
        && !name.chars().any(|c| c.is_control() || "/\\:".contains(c))
        && std::path::Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "srt" | "ass" | "ssa"))
}
pub(super) fn inbox(file: &std::path::Path) -> DawResult<Vec<PathBuf>> {
    super::import_audio::inbox_matching(file, allowed)
}
fn filename(path: &std::path::Path) -> DawResult<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| allowed(s))
        .ok_or_else(|| crate::tr("Выберите файл ASS, SSA или SRT").into())
}
impl Change {
    pub fn read(file: &std::path::Path, id: &str, a: &Value) -> DawResult<Self> {
        if id == "cue.replace_text" {
            let index = a["index"].as_u64().ok_or("index")?.try_into()?;
            let token = a["token"].as_str().ok_or("token")?.to_owned();
            let lines: Vec<String> = serde_json::from_value(a["lines"].clone())?;
            return Ok(Self::Replace {
                index,
                token,
                text: lines.join("\n"),
            });
        }
        if id == "cue.import" {
            let name = a["file"].as_str().ok_or("file")?;
            let path = inbox(file)?
                .into_iter()
                .find(|p| filename(p).ok() == Some(name))
                .ok_or(crate::tr("Нет субтитров с этим именем в Import"))?;
            return Ok(Self::Import(path));
        }
        let track = a["track"].as_str().ok_or("track")?;
        Ok(Self::Configure(
            if track == "project" {
                String::new()
            } else {
                track.to_string()
            },
            serde_json::from_value(a.clone())?,
        ))
    }
}
impl Settings {
    pub fn check(&self) -> Result<(), String> {
        if self.lead > 30_000 || !(-86_400_000..=86_400_000).contains(&self.offset) {
            return Err(crate::tr("Проверьте смещение и отступ").into());
        }
        if self.pattern.chars().any(char::is_control) {
            return Err(crate::tr("Шаблон роли должен быть однострочным").into());
        }
        daw_cues::filter(&self.pattern, &[]).map(|_| ())
    }
}
fn stage(
    engine: &mut super::Engine,
    version: &super::engine::Version,
    raw: &[u8],
) -> DawResult<usize> {
    // Bound each message and avoid splitting a base64 group.
    let mut at = 0;
    for chunk in raw.chunks(36 * 1024) {
        let data = BASE64_STANDARD.encode(chunk);
        let size = data.len();
        if engine.cue_push(version, at, data)? != at + size {
            return Err(crate::tr("Неполная передача субтитров").into());
        }
        at += size;
    }
    Ok(at)
}
impl super::Desk {
    pub(super) fn change_cues(&mut self, change: Change) -> DawResult<String> {
        use std::fs;
        use std::io::Read;
        let s = &self.state;
        let snap = &s.snap;
        if s.film.is_some() {
            return Err(crate::tr("Реплики связаны с видеомонтажом").into());
        }
        if !snap.session.transport.stopped || s.punch.is_some() || s.pending_fader.is_some() {
            return Err(crate::tr(
                "Для правки реплик остановите транспорт и завершите проход фейдера",
            )
            .into());
        }
        let before = snap.session.cue_version;
        let (next, params, warning) = match change {
            Change::Import(path) => {
                let source = filename(&path)?;
                let meta = path.symlink_metadata()?;
                if !meta.is_file() || meta.len() > daw_cues::MAX_BYTES as u64 {
                    return Err(crate::tr("Нужен обычный файл до 32 МиБ").into());
                }
                let mut raw = Vec::new();
                fs::File::open(&path)?
                    .take(daw_cues::MAX_BYTES as u64 + 1)
                    .read_to_end(&mut raw)?;
                let report = daw_cues::parse(&raw)?;
                let warning = if report.skipped > 0 {
                    format!("   ·   {}", report.warning())
                } else {
                    String::new()
                };
                if report.cues.is_empty() {
                    return Err(crate::tr("Не найдено ни одной реплики").into());
                }
                let policy = Settings::default();
                let mut params = serde_json::to_value(&policy)?;
                let mut sheet = Sheet::unfiltered(
                    report.cues,
                    i64::from(snap.session.rate),
                    Arc::new(HashMap::from([(String::new(), policy)])),
                )?;
                sheet.origin = Some(Arc::from(fingerprint(&raw)));
                sheet.scope("", "")?;
                let at = stage(&mut self.engine, &snap.version, &raw)?;
                sheet.embedded = Some(Arc::new(raw));
                params["kind"] = json!("import");
                params["track"] = json!("");
                params["source"] = json!(source);
                params["size"] = json!(at);
                (sheet, params, warning)
            }
            Change::Replace { index, token, text } => {
                let mut sheet = s.cues.clone().ok_or(crate::tr("Нет субтитров"))?;
                let data = sheet
                    .embedded
                    .as_ref()
                    .ok_or(crate::tr("Сначала импортируйте субтитры в сессию"))?;
                if sheet
                    .token(index, &snap.version.instance, before)
                    .as_deref()
                    != Some(token.as_str())
                {
                    return Err(
                        crate::tr("Реплика или выборка изменилась. Откройте её заново").into(),
                    );
                }
                let row = sheet.ids[index];
                let (raw, report) =
                    daw_cues::replace_text(data, row, &sheet.rows[row].text, &text)?;
                let at = stage(&mut self.engine, &snap.version, &raw)?;
                // replace_text verifies identical timing, ordering and actors.
                // Keep the active filter, offsets, lead-in and current row.
                sheet.rows = report.cues.into();
                sheet.embedded = Some(Arc::new(raw));
                let params = json!({"kind":"text","size":at,"origin":sheet.origin.as_deref()});
                (sheet, params, String::new())
            }
            Change::Configure(track, policy) => {
                policy.check()?;
                if self.options.path.is_some() && before == 0 {
                    return Err(crate::tr(
                        "Сначала импортируйте внешний файл субтитров в рабочую сессию",
                    )
                    .into());
                }
                let name = if track.is_empty() {
                    ""
                } else {
                    &snap
                        .session
                        .tracks
                        .iter()
                        .find(|t| t.audio && t.id == track)
                        .ok_or(crate::tr("Нет такой аудиодорожки"))?
                        .name
                };
                let mut sheet = s.cues.clone().ok_or(crate::tr("Нет субтитров"))?;
                let mut params = serde_json::to_value(&policy)?;
                Arc::make_mut(&mut sheet.settings).insert(track.clone(), policy);
                sheet.scope(&track, name)?;
                params["kind"] = json!("settings");
                params["track"] = json!(track);
                (sheet, params, String::new())
            }
        };
        let saved = self.engine.cue_edit(&snap.version, params)?;
        let token = saved.session.cue_version;
        if token != before {
            self.cue_versions.retain(|version, _| *version <= before);
            self.cue_versions.insert(before, s.cues.clone());
            self.cue_versions.insert(token, Some(next.clone()));
            self.changed = true;
        }
        let count = next.ids.len();
        self.state.snap = saved;
        self.state.cues = Some(next);
        Ok(crate::i18n::message(
            "Реплик в выборке   ·   {count}{warning}",
            &[format_args!("{count}"), format_args!("{warning}")],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LINES: &str = "[Events]\nFormat: Start, End, Name, Text\n\
        Dialogue: 0:00:00.10,0:00:03.00,Друг,Фон\n\
        Dialogue: 0:00:00.20,0:00:00.30,Анна,Один\n\
        Dialogue: 0:00:00.20,0:00:00.40,Анна,Два\n\
        Dialogue: 0:00:01.50,0:00:02.30,Друг,Три";
    fn xml() -> String {
        let chunks: String = LINES
            .as_bytes()
            .chunks(35)
            .map(|s| format!("<Chunk>{}</Chunk>", BASE64_STANDARD.encode(s)))
            .collect();
        format!(
            r#"<Session><Extra><DAWLabSubtitles version="1" source="/unused" offset-ms="25">{chunks}
        <Track id="2" pattern="^Друг$" offset-ms="-120" lead-ms="50" visible="0"/>
        </DAWLabSubtitles></Extra></Session>"#
        )
    }
    fn sheet() -> Sheet {
        Sheet::load(&xml(), 48000, &CueOptions::default())
            .unwrap()
            .unwrap()
    }
    #[test]
    fn note_tracks_the_original_ordinal_with_a_new_text_and_filter() {
        let mut s = sheet();
        s.scope("1", "Анна").unwrap();
        let mark = s.mark(1).unwrap();
        assert_eq!(s.marked(&mark), Some((1, false)));
        s.scope("2", "").unwrap();
        assert_eq!(s.marked(&mark), None);
        s.scope("", "").unwrap();
        assert_eq!(s.marked(&mark), Some((2, false)));
        Arc::get_mut(&mut s.rows).unwrap()[2].text = "Новая реплика".into();
        assert_eq!(s.marked(&mark), Some((2, true)));
        let origin = s.origin.take();
        assert!(s.marked(&mark).is_none());
        s.origin = Some(Arc::from("a".repeat(64)));
        assert!(s.marked(&mark).is_none());
        s.origin = origin;
        Arc::get_mut(&mut s.rows).unwrap()[2].start_ms += 1;
        assert!(s.marked(&mark).is_none());
    }
    #[test]
    fn bounded_audition_does_not_skip_overlapping_lines() {
        let mut s = sheet();
        s.scope("1", "Анна").unwrap();
        assert_eq!(s.span(0, 48000, None).unwrap(), (10800, 15600));
        assert_eq!(s.span(0, 48000, Some(500)).unwrap(), (0, 39600));
        assert_eq!(s.span(0, 48000, Some(1500)).unwrap(), (0, 48000));
        assert!(s.span(0, 15599, None).is_err());
        assert!(s.span(2, 48000, None).is_err());
        s.anchor(0, Some(39600));
        assert_eq!(s.choose(39600, 1), Some(1));
        s.scope("2", "").unwrap();
        assert!(s.span(0, 48000, None).is_err());
        assert!(s.selected.is_none() && s.through.is_none());
    }
    #[test]
    fn embedded_roles_keep_order_and_same_preroll_anchors() {
        let mut s = sheet();
        assert_eq!(s.ids.len(), 4);
        s.scope("1", " АННА ").unwrap();
        assert_eq!(&*s.ids, &[1, 2]);
        assert_eq!(s.bounds(0), (10800, 15600, 0));
        assert_eq!(s.choose(0, 1), Some(0));
        s.selected = Some(0);
        assert_eq!(s.choose(0, 1), Some(1));
        s.selected = Some(1);
        assert_eq!(s.choose(0, 1), None);
        assert_eq!(s.choose(0, -1), Some(0));
        assert_eq!(s.choose(150000, 0), Some(1));
        assert_eq!(s.choose(150000, 1), None);
        assert_eq!(s.page(1, "test", 0)["items"][0]["text"], "Два");
        s.scope("3", "Другая").unwrap();
        assert_eq!(s.ids.len(), 4);
        assert_eq!(s.selected, None);
        assert_eq!(s.window(130000, 140000).next(), Some(0));
        assert!(s.window(145200, 150000).next().is_none());
    }
    #[test]
    fn track_override_and_explicit_pattern_take_precedence() {
        let mut s = sheet();
        s.scope("2", "Анна").unwrap();
        assert_eq!(&*s.ids, &[0, 3]);
        assert!(!s.visible);
        assert_eq!(s.bounds(0), (0, 138240, 0));
        assert_eq!(s.bounds(1), (66240, 104640, 63840));
        let opt = CueOptions {
            pattern: Some("(?i)^АННА$".into()),
            lead: Some(0),
            ..Default::default()
        };
        let mut s = Sheet::load(&xml(), 44100, &opt).unwrap().unwrap();
        s.scope("2", "Друг").unwrap();
        assert_eq!(&*s.ids, &[1, 2]);
        assert_eq!(s.bounds(0), (3528, 7938, 3528));
    }
    #[test]
    fn never_open_saved_path_or_use_partial_subtitles() {
        let options = CueOptions::default();
        let bare = r#"<Session><Extra><DAWLabSubtitles version="1" source="/does/not/exist"/></Extra></Session>"#;
        assert!(Sheet::load(bare, 48000, &options).unwrap().is_none());
        assert!(Sheet::load(&xml().replacen("<Chunk>", "<Chunk>!", 1), 48000, &options).is_err());
        let bad = CueOptions {
            pattern: Some("(".into()),
            ..Default::default()
        };
        assert!(Sheet::load(&xml(), 48000, &bad).is_err());
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::{Arc, Cue, HashMap, Settings, Sheet};
    use std::{hint::black_box, time::Instant};

    fn settings(pattern: &str, offset: i64) -> Settings {
        Settings {
            pattern: pattern.into(),
            auto: true,
            offset,
            lead: 125,
            visible: true,
        }
    }

    fn book(rows: Vec<Cue>, rate: i64) -> Sheet {
        let settings = HashMap::from([
            (String::new(), settings("", 0)),
            ("role".into(), settings("(?i)^ЁЖ$", -10)),
            ("bad".into(), settings("[", 0)),
        ]);
        let mut sheet = Sheet::unfiltered(rows, rate, Arc::new(settings)).unwrap();
        sheet.scope("", "").unwrap();
        sheet
    }

    fn row(i: i64, start_ms: i64, end_ms: i64) -> Cue {
        Cue {
            start_ms,
            end_ms,
            actor: if i % 2 == 0 { "Ёж" } else { "Анна" }.into(),
            text: i.to_string(),
        }
    }

    #[test]
    fn long_background_does_not_spend_the_ruler_budget_on_expired_rows() {
        let n = 100_000;
        let mut s = book(
            (0..n)
                .map(|i| row(i, i, if i == 0 { n + 1 } else { i + 1 }))
                .collect(),
            48_000,
        );
        let here = (n - 1) * 48;
        let shown = s
            .window(here, here + 1)
            .take(1000)
            .filter(|&i| s.bounds(i).1 > here)
            .collect::<Vec<_>>();
        let t = Instant::now();
        for _ in 0..256 {
            black_box(
                s.window(black_box(here), here + 1)
                    .filter(|&i| s.bounds(i).1 > here)
                    .take(3)
                    .count(),
            );
        }
        let query = t.elapsed();
        let candidates = s.window(here, here + 1).count();
        let t = Instant::now();
        for _ in 0..8 {
            s.scope("role", "Анна").unwrap();
            assert_eq!(s.ids.len(), 49_996);
            s.scope("", "").unwrap();
        }
        eprintln!(
            "100k: window items {candidates}, 256 point queries {query:?}, 8 regex/project pairs {:?}",
            t.elapsed()
        );
        assert_eq!(shown, [0, 99_999]);
        assert_eq!(candidates, 2);
    }

    #[test]
    fn dialogue_targets_explicit_selection_then_latest_active_then_next() {
        let mut s = book(
            vec![
                row(0, 10, 200),
                row(1, 20, 90),
                row(2, 20, 40),
                row(3, 240, 250),
            ],
            48_000,
        );
        assert_eq!(s.target(0), Some(0));
        assert_eq!(s.target(20 * 48), Some(2));
        assert_eq!(s.target(40 * 48), Some(1));
        assert_eq!(s.target(90 * 48), Some(0));
        assert_eq!(s.target(200 * 48), Some(3));
        assert_eq!(s.target(250 * 48), None);
        s.anchor(0, None);
        assert_eq!(s.target(20 * 48), Some(0));
    }

    #[test]
    fn exact_windows_match_a_full_scan_in_both_directions_after_scope_changes() {
        let n = 2_003;
        let mut s = book(
            (0..n)
                .map(|i| {
                    let t = (i / 4) * 10;
                    row(i, t, t + if i % 367 == 0 { 900 } else { 1 + (i * 43) % 70 })
                })
                .collect(),
            44_100,
        );
        for (track, name) in [
            ("", ""),
            ("lane", "  анНА "),
            ("role", "Анна"),
            ("other", "Нет роли"),
        ] {
            s.scope(track, name).unwrap();
            let expected: Vec<_> = (0..n)
                .filter(|i| match track {
                    "role" => i % 2 == 0 && s.rows[*i as usize].end_ms > 10,
                    "lane" => i % 2 == 1,
                    _ => true,
                })
                .map(|i| i as usize)
                .collect();
            assert_eq!(s.ids.as_ref(), expected);
            for j in 0..750 {
                let left = (j * 14591) % 258_000 - 1000;
                let right = left + if j % 3 == 0 { 1 } else { 3307 };
                let expected: Vec<_> = (0..s.ids.len())
                    .filter(|&i| {
                        let (a, b, _) = s.bounds(i);
                        a < right && b > left
                    })
                    .collect();
                assert!(s.window(left, right).eq(expected.iter().copied()));
                assert!(
                    s.window(left, right)
                        .rev()
                        .eq(expected.iter().rev().copied())
                );
                let mut mixed = s.window(left, right);
                let mut reference = expected.into_iter();
                while reference.len() != 0 {
                    assert_eq!(mixed.next_back(), reference.next_back());
                    assert_eq!(mixed.next(), reference.next());
                }
                assert_eq!(mixed.next_back(), None);
                assert_eq!(mixed.next(), None);
            }
            assert!(s.window(1, 1).next().is_none());
            assert!(s.window(20, 10).next_back().is_none());
        }
    }

    #[test]
    fn scope_errors_leave_navigation_intact_and_lead_in_uses_sample_boundaries() {
        let mut s = book(
            vec![
                row(0, 0, 10),
                row(1, 50, 80),
                row(2, 136, 250),
                row(3, 136, 260),
                row(4, 136, 270),
            ],
            44_100,
        );
        s.scope("role", "Анна").unwrap();
        assert_eq!(s.ids.as_ref(), [2, 4]);
        // 136 - 10 - 125 = 1 ms. The two rows share a locate but not an end.
        assert_eq!(s.bounds(0), (5557, 10584, 44));
        assert_eq!(s.bounds(1), (5557, 11466, 44));
        assert_eq!(s.choose(44, 1), Some(0));
        s.anchor(0, None);
        let before = s.ids.clone();
        assert!(s.scope("bad", "").is_err());
        assert!(Arc::ptr_eq(&before, &s.ids));
        assert_eq!(s.scope, "role");
        assert_eq!(s.choose(43, 1), Some(0));
        assert_eq!(s.choose(44, 1), Some(1));
        assert_eq!(s.choose(10583, 1), Some(1));
        assert_eq!(s.choose(10584, 1), None);
        assert_eq!(s.choose(10584, 0), Some(0));
        s.scope("", "").unwrap();
        assert_eq!(s.choose(44, 0), None);
        assert_eq!(s.ids.len(), 5);
    }

    #[test]
    fn role_shortcuts_and_regex_keep_exact_spellings_and_anonymous_rows() {
        let actors = [
            "Ян", "Б", "В", "Б", "В", "А", "Г", "Д", "Е", "", "", "Ёж", "ёж", "Ян",
        ];
        let rows = actors
            .iter()
            .enumerate()
            .map(|(i, actor)| {
                let mut cue = row(i as i64, 10, 11);
                cue.actor = actor.to_string();
                cue
            })
            .collect();
        let mut s = book(rows, 48_000);
        assert_eq!(
            s.popular_actors()
                .iter()
                .map(|(a, n)| (a.as_str(), *n))
                .collect::<Vec<_>>(),
            [("Б", 2), ("В", 2), ("Ян", 2), ("Ёж", 1), ("А", 1), ("Г", 1)]
        );
        s.scope("lane", "  ЁЖ ").unwrap();
        assert_eq!(s.ids.as_ref(), [11, 12]);
        s.scope("role", "Ян").unwrap();
        assert_eq!(s.ids.as_ref(), [11, 12]);
        for pattern in [
            "^$",
            "^Ян$",
            "^(Б|Е)$",
            "(?i)^ЁЖ$",
            "^Ёж$",
            "несуществующая",
        ] {
            Arc::make_mut(&mut s.settings).insert("role".into(), settings(pattern, 0));
            s.scope("role", "Анна").unwrap();
            assert_eq!(s.ids.as_ref(), daw_cues::filter(pattern, &actors).unwrap());
        }
        assert!(s.ids.is_empty());
        assert_eq!(s.target(0), None);
        s.scope("lane", "Ян").unwrap();
        assert_eq!(s.ids.as_ref(), [0, 13]);
        s.scope("lane", "пропуск").unwrap();
        assert_eq!(s.ids.len(), actors.len());
        s.scope("", "Б").unwrap();
        assert_eq!(s.ids.len(), actors.len());
    }

    #[test]
    fn cached_track_and_project_keep_distinct_menu_ids_and_current_settings() {
        let mut s = book(vec![row(0, 20, 30), row(1, 30, 40), row(2, 50, 60)], 48_000);
        let project = s.times.clone();
        let project_ids = s.ids.clone();
        s.scope("role", "").unwrap();
        let filtered = s.times.clone();
        let filtered_ids = s.ids.clone();
        s.anchor(0, Some(3000));
        s.scope("", "").unwrap();
        assert!(Arc::ptr_eq(&s.times, &project));
        assert!(!Arc::ptr_eq(&s.ids, &project_ids));
        assert!(s.selected.is_none() && s.through.is_none());
        let policy = Arc::make_mut(&mut s.settings).get_mut("role").unwrap();
        policy.lead = 1;
        policy.visible = false;
        s.scope("role", "").unwrap();
        assert!(Arc::ptr_eq(&s.times, &filtered));
        assert!(!Arc::ptr_eq(&s.ids, &filtered_ids));
        assert!(!s.visible);
        assert_eq!(s.bounds(0), (480, 960, 432));
        let current = s.ids.clone();
        s.scope("role", "").unwrap();
        assert!(!Arc::ptr_eq(&s.ids, &current));
        Arc::make_mut(&mut s.settings)
            .get_mut("role")
            .unwrap()
            .offset = -30;
        s.scope("role", "").unwrap();
        assert!(!Arc::ptr_eq(&s.times, &filtered));
        assert_eq!(s.ids.as_ref(), [2]);
        assert_eq!(s.bounds(0), (960, 1440, 912));
        assert_eq!(s.window(1440, 1441).next(), None);
    }

    #[test]
    fn edit_preview_tracks_embedded_row_and_session_without_rehashing_text() {
        let mut s = book(vec![row(0, 20, 40), row(1, 21, 41)], 48_000);
        assert!(s.editable_source(0).is_none());
        assert!(s.edit_snapshot(0, "A", 1).is_none());
        s.embedded = Some(Arc::new(vec![1]));
        assert!(s.editable_source(2).is_none());
        let source = s.edit_snapshot(0, "A", 1).unwrap();
        let same = s.clone();
        assert!(source.unchanged(&same, 0, "A", 1));
        assert!(!source.unchanged(&same, 0, "B", 1));
        assert!(!source.unchanged(&same, 0, "A", 2));
        assert!(!source.unchanged(&same, 1, "A", 1));
        s.scope("role", "").unwrap();
        assert!(!source.unchanged(&s, 0, "A", 1));
        s.scope("", "").unwrap();
        assert!(source.unchanged(&s, 0, "A", 1));
        s.ids = Arc::from([1]);
        assert!(!source.unchanged(&s, 0, "A", 1));
        s.ids = Arc::from([1, 0]);
        assert!(!source.unchanged(&s, 1, "A", 1));
        s.ids = same.ids.clone();
        let mut edited = row(0, 20, 40);
        edited.text = "Правка".into();
        s.rows = Arc::from([edited, row(1, 21, 41)]);
        assert!(!source.unchanged(&s, 0, "A", 1));
        s.rows = same.rows.clone();
        s.embedded = None;
        assert!(!source.unchanged(&s, 0, "A", 1));
    }
}
