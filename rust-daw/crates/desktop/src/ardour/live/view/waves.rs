// SPDX-License-Identifier: GPL-3.0-or-later
//! P1-A04, UX-06/07. Exact signed extrema and RMS at device resolution.
//! Audio files are read only by a display worker. No calls into the live graph.
mod capture;
mod overview;
mod prepared;
#[cfg(test)]
mod probe_test;
#[cfg(test)]
mod projection_test;
#[cfg(test)]
mod request_test;
mod slice;
mod tiles;
use super::*;
use crate::ardour::model::{Region, Source};
pub(super) use capture::Capture;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
type Result<T> = std::result::Result<T, String>;

use crate::ardour::pcm::{self as decoder, BLOCK};
const BLOCKS: usize = 512; // 64 MiB of decoded mono PCM + small reductions.
const GROUP: usize = 128;
const MAX_COLS: usize = 32768;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grid {
    // All coordinates relative to the visible left edge. Keep signed offsets
    // until clipping, even when the file starts several hours off-screen.
    start: i64,
    span: i64,
    width: usize,
    first: usize,
    last: usize,
    frames: u64,
    offset: u64,
}
// During continuous follow, keep the same sample columns while translating
// through the current page. Align the next page to the exact same grid.
// A stopped viewport is always projected again on its own pixel boundaries.
pub(super) fn moving_view(view: Scale, dpi: f32, moving: bool) -> Scale {
    if !moving || view.width * dpi * 2. > MAX_COLS as f32 || view.span > i64::MAX / 2 {
        return view;
    }
    let start = view.start / view.span * view.span;
    let physical = (view.width * dpi).round();
    let shift =
        ((start - view.start) as f64 * f64::from(physical) / view.span as f64).round() as f32 / dpi;
    Scale {
        dpi,
        start,
        span: view.span * 2,
        width: physical * 2. / dpi,
        left: view.left + shift,
    }
}
impl Grid {
    pub fn new(scale: Scale, dpi: f32, start: i64, r: &Region) -> Option<Self> {
        let width = ((scale.width * dpi).round() as usize).clamp(1, MAX_COLS);
        Self::crop(start - scale.start, r.frames, r.offset, scale.span, width)
    }
    fn crop(start: i64, frames: u64, offset: u64, span: i64, width: usize) -> Option<Self> {
        let end = start.saturating_add(i64::try_from(frames).ok()?);
        if span <= 0 || width == 0 || frames == 0 || start >= span || end <= 0 {
            return None;
        }
        let num = |n: i64| i128::from(n.clamp(0, span)) * width as i128;
        let first = (num(start) / i128::from(span)) as usize;
        let last = if span > width as i64 {
            // A fractional last column may start after the final sample.
            (num(end.min(span) - 1) / i128::from(span)) as usize + 1
        } else {
            ((num(end) + i128::from(span) - 1) / i128::from(span)) as usize
        };
        Some(Self {
            start,
            frames,
            offset,
            span,
            width,
            first,
            last,
        })
    }
    pub(super) fn without_offset(self) -> Self {
        Self { offset: 0, ..self }
    }
    pub fn rect(self, logical: f32) -> (f32, f32) {
        let s = logical / self.width as f32;
        (self.first as f32 * s, (self.last - self.first) as f32 * s)
    }
    fn boundary(self, i: usize) -> u64 {
        // A sample belongs to exactly one physical column [x, x+1).
        let n = (i as u128 * self.span as u128).div_ceil(self.width as u128);
        (n as i128 - i128::from(self.start)).clamp(0, self.frames as i128) as u64
    }
    fn trace(self) -> bool {
        self.span <= self.width as i64
    }
    fn range(self) -> std::ops::Range<u64> {
        let extra = u64::from(self.trace());
        self.boundary(self.first).saturating_sub(extra)
            ..(self.boundary(self.last) + extra).min(self.frames)
    }
    // Translate relative to the source sample at the left of the old
    // projection, not the position of the viewport. A zoom changes both.
    fn transform(self, dest: Self) -> (f32, f32) {
        let px = dest.width as f64 / dest.span as f64;
        let ratio = px * self.span as f64 / self.width as f64;
        let shift = (i128::from(dest.start) - i128::from(self.start) + i128::from(self.offset)
            - i128::from(dest.offset)) as f64
            * px
            + self.first as f64 * ratio
            - dest.first as f64;
        (ratio as f32, shift.round() as f32)
    }
    fn x(self, frame: u64) -> f32 {
        (((i128::from(frame) + i128::from(self.start)) * self.width as i128) as f64
            / self.span as f64
            - self.first as f64) as f32
    }
}

#[derive(Clone, Copy, Debug)]
struct Stats {
    low: f32,
    high: f32,
    energy: f64,
}
impl Default for Stats {
    fn default() -> Self {
        Self {
            low: f32::INFINITY,
            high: f32::NEG_INFINITY,
            energy: 0.,
        }
    }
}
impl Stats {
    fn read(data: &[f32]) -> Self {
        let mut a = Self::default();
        for &v in data {
            a.low = a.low.min(v);
            a.high = a.high.max(v);
            a.energy += f64::from(v) * f64::from(v);
        }
        a
    }
    fn add(&mut self, v: Self) {
        self.low = self.low.min(v.low);
        self.high = self.high.max(v.high);
        self.energy += v.energy
    }
    fn finish(self, n: u64, gain: f32) -> Column {
        let a = self.low * gain;
        let b = self.high * gain;
        Column {
            lo: a.min(b),
            hi: a.max(b),
            rms: (self.energy / n as f64).sqrt() as f32 * gain.abs(),
        }
    }
}
#[derive(Clone, Copy, Debug)]
struct Column {
    lo: f32,
    hi: f32,
    rms: f32,
}
struct Block {
    data: Vec<f32>,
    summaries: Vec<Stats>,
}
impl Block {
    fn new(data: Vec<f32>) -> Result<Self> {
        if data.iter().any(|v| !v.is_finite()) {
            return Err(crate::tr("Некорректный PCM").into());
        }
        let summaries = data
            .as_chunks::<GROUP>()
            .0
            .iter()
            .map(|g| Stats::read(g))
            .collect();
        Ok(Self { data, summaries })
    }
    fn stats(&self, a: usize, b: usize) -> Stats {
        let start = a.div_ceil(GROUP);
        let end = b / GROUP;
        if end <= start {
            return Stats::read(&self.data[a..b]);
        }
        let mut s = Stats::read(&self.data[a..start * GROUP]);
        for &group in &self.summaries[start..end] {
            s.add(group)
        }
        s.add(Stats::read(&self.data[end * GROUP..b]));
        s
    }
}

// Use Ardour's file decoder on Linux, also for BWF, FLAC and RF64.
type Guard = Arc<AtomicBool>;
struct Job {
    generation: u64,
    key: (String, usize),
    grid: Grid,
    source: Source,
    shape: Option<Arc<clips::Shape>>,
    rate: u32,
    guard: Guard,
}
type Stored = (PathBuf, u16, u32, u64, prepared::SourceBlock);
#[derive(Default)]
struct Cache {
    blocks: VecDeque<Stored>,
    shaped: usize,
    generation: u64,
    // Preserve a small number of in-flight edit versions even after the
    // renderer hands off the old grid. Blocks only retain Weak references.
    recent: VecDeque<Arc<clips::Shape>>,
}
impl Cache {
    fn get(
        &mut self,
        job: &Job,
        reader: &mut Option<decoder::WaveReader>,
        at: u64,
        origin: u64,
        j: usize,
        stop: u64,
    ) -> Result<(&Block, usize)> {
        let src = &job.source;
        if let Some(i) = self.blocks.iter().position(|(file, ch, rate, start, _)| {
            *start == origin && *ch == src.channel && *rate == job.rate && *file == src.file
        }) {
            let hit = self.blocks.remove(i).unwrap();
            self.blocks.push_front(hit);
        } else {
            if reader.is_none() {
                *reader = Some(decoder::WaveReader::open(src, job.rate)?)
            }
            let raw = Block::new(reader.as_mut().unwrap().read(origin)?)?;
            let entry = prepared::SourceBlock {
                raw,
                prepared: None,
            };
            self.blocks
                .push_front((src.file.clone(), src.channel, job.rate, origin, entry));
            self.trim();
        }
        let block = &mut self.blocks.front_mut().unwrap().4;
        if j >= block.raw.data.len() {
            return Err(crate::tr("Регион выходит за границы PCM").into());
        }
        // Count raw and gain-adjusted data against the same PCM budget.
        // Apply the sample gain before min/max and RMS, even for one-sample peaks.
        let empty = block.prepared.is_none();
        let projected = block.projection(job, at, j, stop)?;
        if empty && projected.is_some() {
            self.shaped += 1;
            self.trim();
        }
        let block = &self.blocks.front().unwrap().4;
        Ok(if let Some(k) = projected {
            (&block.prepared.as_ref().unwrap().data, k)
        } else {
            (&block.raw, j)
        })
    }

    fn trim(&mut self) {
        while self.blocks.len() + self.shaped > BLOCKS {
            if self.blocks.pop_back().unwrap().4.prepared.is_some() {
                self.shaped -= 1;
            }
        }
    }

    fn project(&mut self, job: &Job) -> Result<Arc<[Column]>> {
        if job.guard.load(Ordering::Relaxed) {
            return Err(crate::tr("Отмена").into());
        }
        if self.generation != job.generation {
            // A new work copy may reuse both region IDs and source paths.
            *self = Self {
                generation: job.generation,
                ..Self::default()
            };
        }
        if let Some(shape) = &job.shape {
            if let Some(i) = self.recent.iter().position(|s| Arc::ptr_eq(s, shape)) {
                self.recent.remove(i);
            }
            self.recent.truncate(7);
            self.recent.push_front(shape.clone());
        }
        let grid = job.grid;
        let g = job.source.gain;
        let mut at = grid.range().start;
        let stop = grid.range().end;
        let mut out = Vec::with_capacity(grid.last - grid.first + 2);
        let mut i = grid.first;
        let mut partial = Stats::default();
        let mut reader = None;
        while at < stop {
            if job.guard.load(Ordering::Relaxed) {
                return Err(crate::tr("Отмена").into());
            }
            let absolute = grid.offset.checked_add(at).ok_or(crate::tr("Позиция"))?;
            let origin = absolute / BLOCK * BLOCK;
            let j = (absolute - origin) as usize;
            let (block, mut j) = self.get(job, &mut reader, at, origin, j, stop)?;
            while at < stop && j < block.data.len() {
                if grid.trace() {
                    let v = block.data[j] * g;
                    out.push(Column {
                        lo: v,
                        hi: v,
                        rms: v.abs(),
                    });
                    at += 1;
                    j += 1;
                } else {
                    let bound = grid.boundary(i + 1);
                    let n = (bound - at).min((block.data.len() - j) as u64) as usize;
                    partial.add(block.stats(j, j + n));
                    j += n;
                    at += n as u64;
                    if at == bound {
                        out.push(partial.finish(bound - grid.boundary(i), g));
                        partial = Stats::default();
                        i += 1;
                    }
                }
            }
        }
        Ok(out.into())
    }
}
type LaneKey = (String, usize);
type Answer = (LaneKey, Guard, Result<Arc<[Column]>>);
enum Projection {
    // No queue slot yet. Keep the last drawing, but never its measurements.
    Deferred,
    Pending(slice::Pending),
    Ready(Result<Arc<[Column]>>),
}
struct Entry {
    source: Source,
    rate: u32,
    shape: Option<Arc<clips::Shape>>,
    grid: Grid,
    projection: Projection,
    preview: Option<(Grid, Arc<[Column]>)>,
    last: u64,
}
impl Entry {
    fn seed(&self, tick: u64) -> Option<Self> {
        // A pending job still addresses the old ID. Carry only its drawing
        // over to the new ID and let the next lane request verify the source.
        let (projection, preview) = match self.result() {
            Some(Ok(data)) => (Projection::Ready(Ok(data.clone())), None),
            None => (Projection::Deferred, Some(self.preview.clone()?)),
            Some(Err(_)) => return None,
        };
        Some(Self {
            source: self.source.clone(),
            rate: self.rate,
            shape: self.shape.clone(),
            grid: self.grid,
            projection,
            preview,
            last: tick,
        })
    }

    fn result(&self) -> Option<&Result<Arc<[Column]>>> {
        match &self.projection {
            Projection::Ready(result) => Some(result),
            _ => None,
        }
    }
}
impl Drop for Entry {
    fn drop(&mut self) {
        if let Projection::Pending(job) = &self.projection {
            job.guard.store(true, Ordering::Relaxed);
        }
    }
}
#[derive(serde::Serialize, Clone, Copy, PartialEq, Debug)]
pub(super) struct Probe {
    channel: usize,
    start: i64,
    end: i64,
    low: f32,
    high: f32,
    rms: f32,
}
impl Probe {
    pub fn label(self) -> String {
        let db = |v: f32| {
            if v == 0. {
                "−∞".to_owned()
            } else {
                format!("{:+.1}", 20. * v.log10())
            }
        };
        let peak = db(self.low.abs().max(self.high.abs()));
        if self.end - self.start == 1 {
            crate::i18n::message(
                "Кан. {}   ·   {}   ·   {:+.7}   ·   {} dBFS",
                &[
                    format_args!("{}", self.channel),
                    format_args!("{}", self.start),
                    format_args!("{:+.7}", self.low),
                    format_args!("{}", peak),
                ],
            )
        } else {
            crate::i18n::message(
                "Кан. {}   ·   {}…{}   ·   {:+.4} / {:+.4}   ·   пик {}   RMS {} dBFS",
                &[
                    format_args!("{}", self.channel),
                    format_args!("{}", self.start),
                    format_args!("{}", self.end - 1),
                    format_args!("{:+.4}", self.low),
                    format_args!("{:+.4}", self.high),
                    format_args!("{}", peak),
                    format_args!("{}", db(self.rms)),
                ],
            )
        }
    }
}
impl Grid {
    fn probe(
        self,
        data: &[Column],
        channel: usize,
        gain: f32,
        scale: Scale,
        x: Pixels,
    ) -> Option<Probe> {
        let column =
            f64::from(f32::from(x) - scale.left) * self.width as f64 / f64::from(scale.width);
        let (i, a, b) = if self.trace() {
            let frame =
                (scale.time(x) - scale.start - self.start).clamp(0, self.frames as i64 - 1) as u64;
            (
                frame.checked_sub(self.range().start)? as usize,
                frame,
                frame + 1,
            )
        } else {
            // A device-aligned pointer may round-trip through fractional
            // logical coordinates just below an integral column.
            let pixel = (column.round() as usize).clamp(self.first, self.last - 1);
            (
                pixel - self.first,
                self.boundary(pixel),
                self.boundary(pixel + 1),
            )
        };
        let c = data.get(i)?;
        let lo = c.lo * gain;
        let hi = c.hi * gain;
        Some(Probe {
            channel: channel + 1,
            start: scale.start + self.start + a as i64,
            end: scale.start + self.start + b as i64,
            low: lo.min(hi),
            high: lo.max(hi),
            rms: c.rms * gain.abs(),
        })
    }
}
struct Hover {
    key: (String, usize),
    grid: Grid,
    point: Point<Pixels>,
    scale: Scale,
    gain: f32,
}
pub(super) struct Pool {
    generation: u64,
    tiles: tiles::Tiles,
    overviews: overview::Overviews,
    jobs: SyncSender<Job>,
    done: Receiver<Answer>,
    entries: HashMap<LaneKey, Entry>,
    tick: u64,
    pub(super) submitted: u64,
    compact: usize,
    deferred: usize,
    hover: Option<Hover>,
}
impl Pool {
    pub fn probe(&self) -> Option<Probe> {
        let h = self.hover.as_ref()?;
        let e = self.entries.get(&h.key)?;
        if e.grid != h.grid || self.tick > e.last + 1 {
            return None;
        }
        // Never report a placeholder's amplitudes. Re-read the active column
        // after a same-grid curve change, even if the pointer didn't move.
        let columns = e.result()?.as_ref().ok()?;
        h.grid.probe(columns, h.key.1, h.gain, h.scale, h.point.x)
    }
    fn refresh_hover(&mut self, id: &str, grid: Grid, scale: Scale, gain: f32, dragging: bool) {
        if let Some(h) = &mut self.hover
            && h.key.0 == id
        {
            if dragging
                || h.grid != grid
                || h.scale.start != scale.start
                || h.scale.width != scale.width
                || h.scale.left != scale.left
            {
                self.hover = None;
            } else {
                h.gain = gain;
            }
        }
    }
    pub fn leave(&mut self, point: Point<Pixels>) -> bool {
        if self.hover.as_ref().is_some_and(|h| h.point != point) {
            self.hover = None;
            true
        } else {
            false
        }
    }
    pub fn new() -> Self {
        let (jobs, rx) = mpsc::sync_channel::<Job>(128);
        let (tx, done) = mpsc::sync_channel(128);
        std::thread::spawn(move || {
            let mut cache = Cache::default();
            for job in rx {
                let result = cache.project(&job);
                if tx.send((job.key, job.guard, result)).is_err() {
                    break;
                }
            }
        });
        Self::with_worker(jobs, done)
    }
    fn with_worker(jobs: SyncSender<Job>, done: Receiver<Answer>) -> Self {
        Self {
            generation: 0,
            tiles: tiles::Tiles::default(),
            overviews: Default::default(),
            jobs,
            done,
            entries: HashMap::new(),
            tick: 0,
            submitted: 0,
            compact: 0,
            deferred: 0,
            hover: None,
        }
    }
    pub fn invalidate(&mut self, session_changed: bool) {
        self.hover = None;
        // A clip change normally leaves the other takes and audio files intact.
        // Match per-channel source/grid/curves again when each lane is drawn.
        if session_changed {
            self.generation = self.generation.wrapping_add(1);
            self.entries.clear();
            self.overviews = Default::default();
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut dirty = false;
        while let Ok((id, guard, result)) = self.done.try_recv() {
            dirty |= self.deferred > 0;
            if let Some(e) = self.entries.get_mut(&id)
                && let Projection::Pending(pending) = &e.projection
                && Arc::ptr_eq(&guard, &pending.guard)
            {
                dirty = true;
                e.projection = pending.finish(e.grid, result);
                if matches!(e.projection, Projection::Deferred) {
                    self.deferred += 1;
                    continue;
                }
                if let Projection::Ready(Err(message)) = &e.projection {
                    eprintln!("Волна · {} · канал {} · {message}", id.0, id.1 + 1)
                }
                e.preview = None;
                self.overviews.remember(&id, e);
            }
        }
        dirty
    }
    pub fn begin(&mut self, w: &mut Window) {
        self.tiles.begin(w);
        self.deferred = 0;
        self.compact = 0;
        self.tick += 1;
        self.entries.retain(|_, e| e.last + 2 >= self.tick);
    }
    // Keep an independent entry for the translated copy. A different
    // destination fader must never displace the source's measured columns.
    pub fn seed_copy(&mut self, source: &str, dest: &str) {
        let mut original = (source.to_string(), 0);
        let mut drag = (format!("copy:{source}"), 0);
        loop {
            // The original may already have scrolled out of the active set.
            let moving = self.entries.remove(&drag);
            let source = self.entries.get(&original);
            if moving.is_none() && source.is_none() {
                break;
            }
            if let Some(entry) = moving
                .as_ref()
                .and_then(|e| e.seed(self.tick))
                .or_else(|| source.and_then(|e| e.seed(self.tick)))
            {
                let key = (dest.to_string(), drag.1);
                self.overviews.remember(&key, &entry);
                self.entries.insert(key, entry);
            }
            original.1 += 1;
            drag.1 += 1;
        }
    }
    pub(super) fn reuse(&self) -> Value {
        json!({"exact":self.overviews.exact,"preview":self.overviews.preview,"compact":self.compact})
    }
    pub fn counts(&self) -> [usize; 3] {
        let mut counts = [self.deferred, 0, 0];
        for e in self.entries.values() {
            counts[match &e.projection {
                Projection::Deferred => continue, // already counted by this frame
                Projection::Pending(_) => 0,
                Projection::Ready(Ok(_)) => 1,
                Projection::Ready(Err(_)) => 2,
            }] += 1
        }
        counts
    }
    // A parameter lane is a second view of a region already prepared by
    // the timeline. Never submit/cancel work or install probe handlers here.
    pub fn ghost(&self, id: &str, channel: usize, grid: Grid, style: Style) -> Div {
        let plot = |g, d, s, p| plot(g, d, s, p, Some(self.tiles.clone()));
        let row = div().flex_1().min_h_0().overflow_hidden();
        let original = (id.to_owned(), channel);
        let entry = if style.copy {
            self.entries.get(&(format!("copy:{id}"), channel))
        } else {
            None
        };
        let Some(e) = entry.or_else(|| self.entries.get(&original)) else {
            return row;
        };
        let style = Style {
            ink: 0x9b9b9b,
            ..style
        };
        match e.result() {
            Some(Ok(data)) => row.child(plot(
                e.grid,
                data.clone(),
                style,
                (e.grid != grid).then_some(grid),
            )),
            None => {
                if let Some((old, data)) = &e.preview {
                    row.child(plot(*old, data.clone(), style, Some(grid)))
                } else {
                    row
                }
            }
            _ => row,
        }
    }
    // A translated viewport can have exactly the same sample intervals.
    // Accept a matching in-flight job too: its reply carries the guard, not
    // the old screen coordinates. A deferred request must always retry.
    fn request(
        &mut self,
        original: &LaneKey,
        key: &LaneKey,
        source: &Source,
        sound: (u32, Option<Arc<clips::Shape>>),
        grid: Grid,
        mut preview: Option<(Grid, Arc<[Column]>)>,
    ) -> Option<&Entry> {
        let (rate, shape) = sound;
        let current = self
            .entries
            .get_mut(key)
            .is_some_and(|e| e.reuse_projection(source, rate, shape.as_ref(), grid));
        if current {
            let e = self.entries.get_mut(key)?;
            e.grid = grid;
            e.last = self.tick;
            e.shape = shape;
            return Some(e);
        }
        let cached = self
            .overviews
            .lookup(original, source, rate, &shape, grid, &mut preview);
        let projection = if let Some(data) = cached {
            preview = None;
            Projection::Ready(Ok(data))
        } else {
            let guard = Arc::new(AtomicBool::new(false));
            let job = Job {
                generation: self.generation,
                key: key.clone(),
                source: source.clone(),
                shape: shape.clone(),
                rate,
                grid,
                guard,
            };
            let pending = slice::Pending::new(&job);
            if self.jobs.try_send(job).is_ok() {
                self.submitted += 1;
                Projection::Pending(pending)
            } else {
                self.deferred += 1;
                if preview.is_none() {
                    self.entries.remove(key);
                    return None;
                }
                Projection::Deferred
            }
        };
        self.entries.insert(
            key.clone(),
            Entry {
                source: source.clone(),
                rate,
                shape,
                grid,
                projection,
                preview,
                last: self.tick,
            },
        );
        self.entries.get(key)
    }

    pub fn lane(
        &mut self,
        region: &Region,
        channel: usize,
        sound: (u32, Option<Arc<clips::Shape>>),
        grid: Grid,
        style: Style,
        cx: &Context<Live>,
    ) -> Div {
        let original = (region.id.clone(), channel);
        let key = if style.copy {
            (format!("copy:{}", region.id), channel)
        } else {
            original.clone()
        };
        self.refresh_hover(&key.0, grid, style.scale, style.gain, style.dragging);
        let tiles = self.tiles.clone();
        let plot = |g, d, s, p| plot(g, d, s, p, Some(tiles));
        let preview_key = if style.copy && !self.entries.contains_key(&key) {
            &original
        } else {
            &key
        };
        let (rate, shape) = sound;
        let lane = || div().flex_1().min_h_0().overflow_hidden();
        // Keep the last complete projection of this source while the worker
        // calculates the exact new pixel boundaries. Never probe a preview.
        let mut preview = self
            .entries
            .get(preview_key)
            .filter(|e| {
                e.rate == rate
                    && e.source.file == region.channels[channel].file
                    && e.source.channel == region.channels[channel].channel
                    && e.source.gain == region.channels[channel].gain
            })
            .and_then(|e| match e.result() {
                Some(Ok(data)) => Some((e.grid, data.clone())),
                None => e.preview.clone(),
                _ => None,
            });
        if self
            .entries
            .get(&key)
            .is_some_and(|e| e.source.file != region.channels[channel].file)
        {
            // Switching between dry and rendered Region FX for the same clip.
            // Retain a visual placeholder for the worker handoff, never its measurement.
            if let Some(e) = self.entries.get(&key)
                && e.rate == rate
                && e.grid.frames == grid.frames
                && (e.shape.as_ref().is_some_and(|s| s.effects > 0)
                    || shape.as_ref().is_some_and(|s| s.effects > 0))
                && let Some(Ok(data)) = e.result()
            {
                preview = Some((
                    Grid {
                        offset: grid.offset,
                        ..e.grid
                    },
                    data.clone(),
                ));
            }
            if self.hover.as_ref().is_some_and(|h| h.key == key) {
                self.hover = None
            }
        }
        if style.dragging
            && self
                .entries
                .get(preview_key)
                .is_some_and(|e| e.source.file == region.channels[channel].file)
            && let Some((old, data)) = &preview
            && old.frames == grid.frames
            && old.offset == grid.offset
            && old.span == grid.span
            && old.width == grid.width
            && old.range().start <= grid.range().start
            && old.range().end >= grid.range().end
            && let Some(e) = self.entries.get_mut(preview_key)
            && grid.same_gain(e.shape.as_ref(), shape.as_ref())
            && e.result().is_some()
        {
            e.last = self.tick;
            return lane().child(plot(*old, data.clone(), style, Some(grid)));
        }
        let Some(e) = self.request(
            &original,
            &key,
            &region.channels[channel],
            (rate, shape),
            grid,
            preview,
        ) else {
            return lane();
        };
        let lane = lane();
        match e.result() {
            Some(Ok(data)) => lane
                .child(plot(grid, data.clone(), style, None))
                .cursor_crosshair()
                .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                    if !e.dragging() {
                        v.waves.hover = Some(Hover {
                            key: key.clone(),
                            grid,
                            point: e.position,
                            scale: style.scale,
                            gain: style.gain,
                        });
                        cx.notify();
                    }
                })),
            Some(Err(_)) => lane.child(label(crate::tr("Нет PCM"), RED).text_size(px(10.))),
            None => {
                if let Some((old, data)) = &e.preview {
                    lane.child(plot(*old, data.clone(), style, Some(grid)))
                } else {
                    lane.child(div().h(px(1.)).bg(rgb(0x756b60)))
                }
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct Style {
    pub dragging: bool,
    pub copy: bool,
    pub scale: Scale,
    pub ink: u32,
    pub gain: f32,
    pub magnify: u16,
    pub log: bool,
    pub rms: bool,
    pub rectified: bool,
    pub zero: bool,
}
// Transfer from Ardour WaveView (GPL-2.0-or-later)
// Copyright (C) 2011-2013 Paul Davis <paul@linuxaudiosystems.com>
// Copyright (C) 2017 Tim Mayberry <mojofunk@gmail.com>
// Copyright (C) 2017-2019 Robin Gareus <robin@gareus.org>
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/waveview/wave_view.cc#L213-L224
// Use a direct log10 for GPUI, retain polarity. View gain never changes the
// over indicator, which refers to the source with static region gain.
fn transfer(v: f32, log: bool) -> f32 {
    let v = v.clamp(-1., 1.);
    if log && v != 0. {
        v.signum() * (1. + 20. * v.abs().log10() / 192.).max(0.).powi(8)
    } else {
        v
    }
}
fn plot(
    grid: Grid,
    data: Arc<[Column]>,
    style: Style,
    preview: Option<Grid>,
    tiles: Option<tiles::Tiles>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            paint_plot(grid, data, style, preview, tiles, b, w);
        },
    )
    .size_full()
}
fn paint_plot(
    grid: Grid,
    data: Arc<[Column]>,
    style: Style,
    preview: Option<Grid>,
    tiles: Option<tiles::Tiles>,
    b: Bounds<Pixels>,
    w: &mut Window,
) {
    let dpi = w.scale_factor();
    let width = (f32::from(b.size.width) * dpi).round();
    let height = (f32::from(b.size.height) * dpi).round();
    if width < 1. || height < 1. || data.is_empty() {
        return;
    }
    let visible = preview.map_or(0..data.len(), |dest| grid.preview_columns(dest));
    let Some(columns) = data.get(visible.clone()).filter(|c| !c.is_empty()) else {
        return;
    };
    let origin = point(
        px((f32::from(b.origin.x) * dpi).round() / dpi),
        px((f32::from(b.origin.y) * dpi).round() / dpi),
    );
    let at = |x: f32, y: f32| origin + point(px(x / dpi), px(y / dpi));
    let rect = |w: &mut Window, x: f32, y: f32, dx: f32, dy: f32, c: u32| {
        if dy > 0. && dx > 0. {
            w.paint_quad(fill(
                Bounds::new(at(x, y), size(px(dx / dpi), px(dy / dpi))),
                rgb(c),
            ));
        }
    };
    let mid = ((height - 1.) * 0.5).floor();
    let y = |v: f32| {
        let v = transfer(v * f32::from(style.magnify), style.log);
        if style.rectified {
            ((1. - v.abs()) * height).floor().min(height - 1.)
        } else {
            mid * (1. - v)
        }
    };
    let dx = width / (grid.last - grid.first) as f32;
    // Shift by source position and account for clipping at both viewport edges.
    let (dx, shift) = match preview {
        Some(_) if grid.trace() => (1., 0.),
        Some(dest) => Grid {
            first: grid.first + visible.start,
            ..grid
        }
        .transform(dest),
        None => (dx, 0.),
    };
    let base = style.ink;
    let inner = tint(base, 0xfff9ea, 60);
    let edge = 0x101010;
    let zero = 0x6c6c6c;
    let over = |w: &mut Window, x: f32, lo: f32, hi: f32| {
        let h = (height * 0.055).clamp(2., 5. * dpi).min(height);
        if hi >= 1. || (style.rectified && lo <= -1.) {
            rect(w, x, 0., dx.max(1.), h, 0xff4846)
        }
        if !style.rectified && lo <= -1. {
            rect(w, x, height - h, dx.max(1.), h, 0xff4846)
        }
    };
    if style.zero && !style.rectified && grid.trace() {
        rect(w, 0., mid, width, 1., zero);
    }
    if height >= 96. * dpi && width > 40. * dpi {
        // -6 and -12 dBFS marks are in signal units even in log view.
        for level in [0.5011872f32, 0.25118864] {
            if level * f32::from(style.magnify) < 1. {
                for value in [level, -level] {
                    if style.rectified && value < 0. {
                        continue;
                    }
                    rect(w, 0., y(value).round(), 5. * dpi, 1., inner);
                    rect(w, width - 5. * dpi, y(value).round(), 5. * dpi, 1., inner);
                }
            }
        }
    }
    if !grid.trace()
        && let Some(bank) = tiles
        && let Some(bitmap) = bank.group(
            &data,
            visible.clone(),
            std::iter::empty(),
            (columns.len(), height as usize),
            dpi,
            style,
        )
    {
        let area = Bounds::new(
            at(shift, 0.),
            size(
                px((columns.len() as f32 * dx).round().max(1.) / dpi),
                px(height / dpi),
            ),
        );
        if w.paint_image(b, area, Default::default(), bitmap.image, 0, false)
            .is_ok()
        {
            if !bitmap.joins.is_empty() {
                let mut path = PathBuilder::stroke(px((1.45 / dpi).max(0.85)));
                for &(x, a, b) in bitmap.joins.iter() {
                    path.move_to(at(shift + dx * (x - 0.5), a));
                    path.line_to(at(shift + dx * (x + 0.5), b));
                }
                if let Ok(p) = path.build() {
                    w.paint_path(p, rgb(base))
                }
            }
            return;
        }
    }
    let mut path = PathBuilder::stroke(px((1.45 / dpi).max(0.85)));
    if grid.trace() {
        // Map each sample directly onto the destination. Rounding the old
        // origin before scaling shifts a fractional zoom by up to half a pixel.
        let dest = preview.unwrap_or(grid);
        let first =
            (i128::from(grid.range().start) + visible.start as i128 + i128::from(grid.offset)
                - i128::from(dest.offset)) as u64;
        let dots = dest.width as f32 / dest.span as f32 >= 4. * dpi;
        for (i, c) in columns.iter().enumerate() {
            let x = dest.x(first + i as u64) * dx;
            let v = c.hi * style.gain;
            let tip = at(x, y(v));
            if i == 0 {
                path.move_to(tip)
            } else {
                path.line_to(tip)
            }
            if dots || columns.len() == 1 {
                let d = (dpi * 3.).round();
                rect(w, x - d / 2., y(v) - d / 2., d, d, base);
            }
            over(w, x, v, v);
        }
        if let Ok(p) = path.build() {
            w.paint_path(p, rgb(base))
        }
    } else {
        let mut last: Option<(f32, f32)> = None;
        for (i, col) in columns.iter().enumerate() {
            let x = (i as f32 * dx).round();
            let width = (((i + 1) as f32 * dx).round() - x).max(1.);
            let x = x + shift;
            let a = col.lo * style.gain;
            let b = col.hi * style.gain;
            let (lo, hi) = (a.min(b), a.max(b));
            let (top, bottom) = if style.rectified {
                (y(hi.abs().max(lo.abs())), height - 1.)
            } else {
                (y(hi).round_ties_even(), y(lo).round_ties_even())
            };
            if let Some((prev_top, prev_bottom)) = last {
                if prev_bottom + 1. < top {
                    path.move_to(at(x - 0.5, prev_bottom));
                    path.line_to(at(x + 0.5, top));
                } else if prev_top > bottom + 1. {
                    path.move_to(at(x - 0.5, prev_top));
                    path.line_to(at(x + 0.5, bottom));
                }
            }
            last = Some((top, bottom));
            rect(w, x, top, width, bottom - top + 1., base);
            // WaveView::draw_waveform_image (same reference above, L506–749).
            // Draw terminals in physical pixels. Preserve quiet signals
            // at the origin rather than overwriting them with the axis.
            if style.rectified || bottom - top > 2. {
                rect(w, x, top, width, 1., edge);
                if !style.rectified {
                    rect(w, x, bottom, width, 1., edge);
                }
                if style.rms {
                    let rms = col.rms * style.gain.abs();
                    let u = y(rms).round().max(top + 1.);
                    let v = if style.rectified {
                        bottom
                    } else {
                        y(-rms).round().min(bottom - 1.)
                    };
                    rect(w, x, u, width, v - u + 1., inner);
                }
            }
            if style.zero && !style.rectified && (bottom - top >= 5. || top > mid || bottom < mid) {
                rect(w, x, mid, width, 1., zero);
            }
            over(w, x, lo, hi);
        }
        if let Ok(p) = path.build() {
            w.paint_path(p, rgb(base))
        }
    }
}

// Very short, adjacent regions share the geometry of the track. Only use
// their exact settled projection. A cache miss, a new fade or a zoom must
// enter the normal request/preview path above.
pub(super) struct MiniWave {
    tiles: tiles::Tiles,
    columns: Vec<Arc<[Column]>>,
    grid: Grid,
    style: Style,
}
impl Pool {
    pub(super) fn mini(
        &mut self,
        r: &Region,
        rate: u32,
        shape: Option<&Arc<clips::Shape>>,
        grid: Grid,
        style: Style,
    ) -> Option<MiniWave> {
        if r.channels.is_empty() || grid.trace() || style.dragging || style.copy {
            return None;
        }
        let mut columns = Vec::with_capacity(r.channels.len());
        for (i, c) in r.channels.iter().enumerate() {
            let e = self.entries.get_mut(&(r.id.clone(), i))?;
            if e.grid != grid
                || e.rate != rate
                || !grid.same_gain(e.shape.as_ref(), shape)
                || e.source.file != c.file
                || e.source.channel != c.channel
                || e.source.gain != c.gain
            {
                return None;
            }
            columns.push(e.result()?.as_ref().ok()?.clone());
            e.last = self.tick;
        }
        self.refresh_hover(&r.id, grid, style.scale, style.gain, false);
        self.compact += 1;
        Some(MiniWave {
            tiles: self.tiles.clone(),
            columns,
            grid,
            style,
        })
    }
}
impl MiniWave {
    pub(super) fn joins(&self, b: &Self) -> bool {
        self.columns.len() == b.columns.len()
            && self.style.ink == b.style.ink
            && self.style.gain.to_bits() == b.style.gain.to_bits()
    }
    pub(super) fn chain<'a>(
        &self,
        others: impl Iterator<Item = &'a Self> + Clone,
        b: Bounds<Pixels>,
        w: &mut Window,
    ) -> bool {
        let dpi = w.scale_factor();
        let width = (f32::from(b.size.width) * dpi).round() as usize;
        let height = (f32::from(b.size.height) * dpi).round() as usize;
        let n = self.columns.len();
        if width > 4096 || height < n || !height.is_multiple_of(n) {
            return false;
        }
        let h = height / n;
        let mut images = Vec::with_capacity(n);
        for (i, c) in self.columns.iter().enumerate() {
            let rest = others.clone().map(|wave| &wave.columns[i]);
            let Some(tile) = self
                .tiles
                .group(c, 0..c.len(), rest, (width, h), dpi, self.style)
            else {
                return false;
            };
            images.push(tile);
        }
        for (i, tile) in images.into_iter().enumerate() {
            let origin = b.origin + point(px(0.), px((i * h) as f32 / dpi));
            let bounds = Bounds::new(origin, size(b.size.width, px(h as f32 / dpi)));
            if w.paint_image(bounds, bounds, Default::default(), tile.image, 0, false)
                .is_err()
            {
                return false;
            }
            if !tile.joins.is_empty() {
                let mut path = PathBuilder::stroke(px((1.45 / dpi).max(0.85)));
                for &(x, a, b) in tile.joins.iter() {
                    path.move_to(origin + point(px((x - 0.5) / dpi), px(a / dpi)));
                    path.line_to(origin + point(px((x + 0.5) / dpi), px(b / dpi)));
                }
                if let Ok(p) = path.build() {
                    w.paint_path(p, rgb(self.style.ink));
                }
            }
        }
        true
    }
    pub(super) fn render(&self, b: Bounds<Pixels>, w: &mut Window) {
        let n = self.columns.len() as f32;
        let dpi = w.scale_factor();
        let size_y = f32::from(b.size.height) * dpi / n;
        for (i, col) in self.columns.iter().enumerate() {
            let y = (size_y * i as f32).round() / dpi;
            let h = (size_y * (i + 1) as f32).round() / dpi - y;
            if h <= 0. {
                continue;
            }
            let bounds = Bounds::new(b.origin + point(px(0.), px(y)), size(b.size.width, px(h)));
            w.with_content_mask(Some(ContentMask { bounds }), |w| {
                paint_plot(self.grid, col.clone(), self.style, None, None, bounds, w)
            });
        }
    }
    pub(super) fn hover(&self, v: &mut Live, id: &str, b: Bounds<Pixels>, at: Point<Pixels>) {
        let y = f32::from(at.y - b.top()) / f32::from(b.size.height).max(1.);
        let ch = ((y * self.columns.len() as f32) as usize).min(self.columns.len() - 1);
        v.waves.hover = Some(Hover {
            key: (id.to_owned(), ch),
            grid: self.grid,
            point: at,
            scale: self.style.scale,
            gain: self.style.gain,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, AtomicBool, Block, Cache, Grid, Job, Ordering, Source, transfer};
    pub(super) fn file(n: u64) -> (tempfile::TempDir, Job, Vec<f32>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("phase.wav");
        let mut w = hound::WavWriter::create(
            &file,
            hound::WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        let samples: Vec<_> = (0..n)
            .map(|i| match i {
                0..=2 => 12.,
                _ if i == n - 1 => 1.25,
                32767 => -0.75,
                32768 => 1.,
                _ => ((i * 11179 % 513) as f32 + 1.) / 1024.,
            })
            .collect();
        for &v in &samples {
            w.write_sample(v).unwrap();
            w.write_sample(-v).unwrap();
        }
        w.finalize().unwrap();
        (
            dir,
            Job {
                generation: 0,
                key: ("source".into(), 0),
                grid: Grid::crop(0, n - 3, 3, n as i64 - 3, 123).unwrap(),
                source: Source {
                    file,
                    channel: 0,
                    gain: 1.,
                },
                shape: None,
                rate: 44100,
                guard: Arc::new(AtomicBool::new(false)),
            },
            samples,
        )
    }
    #[test]
    fn reuse_only_phase_aligned_columns_of_the_same_source() {
        let (_dir, j, _samples) = file(1003);
        let mut cache = super::overview::Overviews::default();
        let grid = Grid::crop(25, 1000, 3, 2000, 400).unwrap();
        let mut worker = Cache::default();
        let mut j = j;
        j.grid = grid;
        let data = worker.project(&j).unwrap();
        let ready = super::Entry {
            source: j.source.clone(),
            rate: j.rate,
            shape: None,
            grid,
            projection: super::Projection::Ready(Ok(data.clone())),
            preview: None,
            last: 0,
        };
        cache.remember(&j.key, &ready);
        let aligned = Grid::crop(30, 1000, 3, 2000, 400).unwrap();
        let midway = Grid::crop(31, 1000, 3, 2000, 400).unwrap();
        let clipped = Grid::crop(-5, 1000, 3, 2000, 400).unwrap();
        let trimmed = Grid::crop(30, 1000, 4, 2000, 400).unwrap();
        let mut preview = None;
        let found = cache
            .lookup(&j.key, &j.source, j.rate, &None, aligned, &mut preview)
            .unwrap();
        assert!(Arc::ptr_eq(&found, &data));
        assert!(preview.is_none());
        for g in [midway, clipped] {
            let mut preview = None;
            assert!(
                cache
                    .lookup(&j.key, &j.source, j.rate, &None, g, &mut preview)
                    .is_none()
            );
            assert_eq!(preview.unwrap().0, grid);
        }
        let mut other = j.source.clone();
        other.channel = 1;
        for (src, rate, g) in [
            (&other, j.rate, aligned),
            (&j.source, j.rate + 1, aligned),
            (&j.source, j.rate, trimmed),
        ] {
            let mut preview = None;
            assert!(
                cache
                    .lookup(&j.key, src, rate, &None, g, &mut preview)
                    .is_none()
            );
            assert!(preview.is_none());
        }
    }

    #[test]
    fn overview_retains_last_crop_and_wider_projection_without_confusing_phases() {
        let (_dir, j, _) = file(1003);
        let mut views = super::overview::Overviews::default();
        let mut job = j;
        let mut worker = Cache::default();
        let mut add = |grid| {
            job.grid = grid;
            let data = worker.project(&job).unwrap();
            let ready = super::Entry {
                source: job.source.clone(),
                rate: job.rate,
                shape: None,
                grid,
                projection: super::Projection::Ready(Ok(data.clone())),
                preview: None,
                last: 0,
            };
            views.remember(&job.key, &ready);
            data
        };
        let wide = Grid::crop(25, 1000, 3, 2000, 400).unwrap();
        let phase = Grid::crop(27, 1000, 3, 2000, 400).unwrap();
        let close = Grid::crop(-50, 1000, 3, 100, 400).unwrap();
        let _ = add(wide);
        let a = add(phase);
        let b = add(close);
        let mut preview = None;
        for (g, expected) in [(close, b), (phase, a)] {
            let d = views
                .lookup(&job.key, &job.source, job.rate, &None, g, &mut preview)
                .unwrap();
            assert!(Arc::ptr_eq(&d, &expected));
            assert!(preview.is_none());
        }
        assert!(
            views
                .lookup(&job.key, &job.source, job.rate, &None, wide, &mut preview)
                .is_none()
        );
        assert_eq!(preview.unwrap().0, phase);
    }

    #[test]
    fn aligned_reuse_has_identical_sample_boundaries_at_fractional_zoom() {
        let mut hits = 0;
        for (span, w) in [(500, 300), (730, 1022), (122, 244), (1024, 776)] {
            for x in [-23, 1, 7, 30, 51, 55, 120] {
                for delta in -24..=24 {
                    let g = |at| Grid::crop(at, 90, 3, span, w);
                    if let (Some(a), Some(b)) = (g(x), g(x + delta))
                        && a.same_columns(b)
                    {
                        assert_eq!(a.range(), b.range());
                        for i in 0..=a.last - a.first {
                            assert_eq!(a.boundary(a.first + i), b.boundary(b.first + i));
                        }
                        hits += usize::from(delta != 0);
                    }
                }
            }
        }
        assert!(hits > 10);
    }

    #[test]
    fn sample_curve_before_reduction_with_shared_pcm_and_trimmed_offset() {
        use super::clips::{Curve, Shape};
        let (_dir, mut job, input) = file(65541);
        let curve = |points| {
            Arc::new(Curve {
                knots: vec![],
                points,
                mode: "linear".into(),
                upper: 2.,
            })
        };
        let mut cache = Cache::default();
        job.grid = Grid::crop(0, 65538, 3, 65538, 1).unwrap();
        let raw = cache.project(&job).unwrap();
        assert_eq!((raw[0].lo, raw[0].hi), (-0.75, 1.25));
        let shape = Shape {
            rgroup: 0,
            layer: 0,
            opaque: true,
            position_locked: false,
            sync: None,
            inverse: [None, None],
            name: String::new(),
            tags: String::new(),
            effects: 0,
            sources: vec![],
            limit: 65541,
            locked: false,
            fade_in: curve(vec![(0, 0.), (100, 1.)]),
            fade_out: curve(vec![(0, 1.), (100, 0.)]),
            env: curve(vec![
                (0, 1.),
                (32764, 1.),
                (32765, 2.),
                (32766, 1.),
                (65538, 1.),
            ]),
            trim: None,
            fader: Some((15000, curve(vec![(15000, 0.5), (80538, 0.5)]))),
            in_on: true,
            out_on: true,
            enabled: true,
            fades: true,
            show_fades: true,
        };
        job.shape = Some(Arc::new(shape));
        let result = cache.project(&job).unwrap();
        // One sample bump spans the raw block boundary. A peak taken before
        // applying the fade would select the wrong (last) sample.
        assert_eq!((result[0].lo, result[0].hi), (-0.375, 1.));
        let mut sum = 0.;
        for (i, &sample) in input[3..].iter().enumerate() {
            let fade = i.min(65538 - i).min(100) as f64 / 100.;
            sum += (f64::from(sample) * fade * if i == 32765 { 1. } else { 0.5 }).powi(2);
        }
        assert!((f64::from(result[0].rms) - (sum / 65538.).sqrt()).abs() < 1e-7);
        let old_grid = job.grid;
        job.grid = Grid::crop(-32764, 65538, 3, 2, 400).unwrap();
        let trace = cache.project(&job).unwrap();
        assert_eq!((trace[1].lo, trace[2].hi), (-0.375, 1.));
        // A 12 dB trim ramp centred on the one-sample transient.
        // Logarithmic interpolation gives 0.5 at the midpoint, not 0.625.
        let sh = Arc::make_mut(job.shape.as_mut().unwrap());
        sh.trim = Some((
            15000,
            Arc::new(Curve {
                mode: "log".into(),
                knots: vec![],
                points: vec![(47764, 1.), (47766, 0.25)],
                upper: 10.,
            }),
        ));
        let trimmed = cache.project(&job).unwrap();
        assert_eq!((trimmed[1].lo, trimmed[2].hi), (-0.375, 0.5));
        job.grid = old_grid;
        job.shape = None;
        let clean = cache.project(&job).unwrap();
        assert_eq!(
            (clean[0].lo, clean[0].hi, clean[0].rms),
            (raw[0].lo, raw[0].hi, raw[0].rms)
        );
    }

    #[test]
    fn exact_columns_match_direct_assignment_at_arbitrary_offsets_and_dpi() {
        let (_dir, mut job, input) = file(262150);
        let mut cache = Cache::default();
        for (start, span, width) in [
            (0, 262147, 1),
            (0, 262147, 3839),
            (3, 262154, 1919),
            (-3603, 94913, 1024),
            (-32500, 2693, 1919),
            (-256724, 5422, 4000),
            (-262146, 3102, 888),
        ] {
            let grid = Grid::crop(start, 262147, 3, span, width).unwrap();
            job.grid = grid;
            for (ch, g) in [(0, 1.), (1, 1.), (0, -0.5)] {
                job.source.channel = ch;
                job.source.gain = g;
                let data = cache.project(&job).unwrap();
                let mut reference = vec![Vec::<f32>::new(); width];
                for (i, &sample) in input[3..].iter().enumerate() {
                    let time = start + i as i64;
                    if (0..span).contains(&time) {
                        reference[time as usize * width / span as usize].push(if ch == 0 {
                            g * sample
                        } else {
                            -sample
                        });
                    }
                }
                let mut n = 0;
                for (x, col) in reference.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
                    assert_eq!(grid.first + n, x);
                    let low = col.iter().copied().fold(f32::INFINITY, f32::min);
                    let high = col.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let rms = (col.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>()
                        / col.len() as f64)
                        .sqrt() as f32;
                    assert_eq!((low, high), (data[n].lo, data[n].hi));
                    assert!((rms - data[n].rms).abs() < 1e-6);
                    n += 1;
                }
                assert_eq!(n, data.len());
                assert_eq!(n, grid.last - grid.first);
            }
        }
        assert_eq!(cache.blocks.len(), 18);
    }
    #[test]
    fn log_display_matches_ardour_waveview_reference() {
        // alt_log_meter(20.f*log10f(x)) compiled from the upstream lines
        // above. Use the same input dB rather than testing fast_log10.
        let reference = [
            1.,
            0.4147799313,
            0.154290393,
            0.049909316,
            0.01340708509,
            0.002779027214,
            0.0003910660744,
            2.894789031e-5,
            5.953741606e-7,
            2.328306437e-10,
            0.,
        ];
        let mut x = 1f32;
        for value in reference {
            assert!((f64::from(transfer(x, true)) - value).abs() < 2e-7);
            assert_eq!(transfer(-x, true), -transfer(x, true));
            x /= 10.;
        }
    }
    #[test]
    fn zoom_preview_preserves_source_position_through_clipped_edges() {
        let a = Grid::crop(-12000, 50000, 0, 24000, 300).unwrap();
        for (start, span, width) in [
            (-16000, 12000, 300),
            (-9000, 48000, 600),
            (3000, 96000, 377),
        ] {
            let b = Grid::crop(start, 50000, 0, span, width).unwrap();
            let (scale, shift) = a.transform(b);
            for frame in [12000, 20000, 24000] {
                assert!((a.x(frame) * scale + shift - b.x(frame)).abs() <= 0.51);
            }
        }
    }
    #[test]
    fn left_trim_preview_crops_in_source_space() {
        let start = Grid::crop(200, 1000, 90, 2000, 400).unwrap();
        let cropped = Grid::crop(325, 875, 215, 2000, 400).unwrap();
        let (scale, shift) = start.transform(cropped);
        assert_eq!((scale, shift), (1., -25.));
        assert_eq!(start.x(325) + shift, cropped.x(200));
    }
    #[test]
    fn continuous_follow_uses_a_stable_page_during_motion() {
        for dpi in [1., 1.25, 1.5, 1.75, 2.] {
            for start in [0, 1, 996, 997, 998, 1234567, 9_000_000_000i64] {
                let view = super::Scale {
                    start,
                    dpi: 1.,
                    span: 997,
                    width: 1605.,
                    left: 315.,
                };
                let tile = super::moving_view(view, dpi, true);
                assert!(tile.start <= start && start + view.span <= tile.start + tile.span);
                assert_eq!(tile.start % view.span, 0);
                assert_eq!(tile.span, view.span * 2);
                for frame in [start, start + 1, start + 500, start + 996] {
                    // Two half-pixel roundings (position and width).
                    let delta = (tile.left + tile.x(frame)) - (view.left + view.x(frame));
                    assert!(delta.abs() * dpi <= 1.01, "{delta} at {dpi}");
                }
                let exact = super::moving_view(view, dpi, false);
                assert_eq!(exact.start, view.start);
                assert_eq!(exact.width, view.width);
            }
        }
    }
    #[test]
    fn individual_samples_have_correct_polarity_and_fractional_positions() {
        let (_dir, mut job, input) = file(40000);
        let mut cache = Cache::default();
        let grid = Grid::crop(-32764, 39997, 3, 7, 111).unwrap();
        job.grid = grid;
        assert_eq!(grid.range(), 32763..32772);
        let data = cache.project(&job).unwrap();
        for (i, c) in data.iter().enumerate() {
            assert_eq!(c.lo, input[32766 + i]);
            assert_eq!(c.hi, c.lo);
            assert!((grid.x(32763 + i as u64) - (i as f32 - 1.) * 111. / 7.).abs() < 1e-5);
        }
        assert_eq!(data[1].lo, -0.75);
        assert_eq!(data[2].hi, 1.);
        assert_eq!(transfer(-0.2, true), -transfer(0.2, true));
        assert_eq!(transfer(0., true), 0.);
        assert!(transfer(0.02, true) > 0.02);
        assert_eq!(transfer(1.25, false), 1.);
        assert!(Grid::crop(-39997, 39997, 3, 7, 111).is_none());
        assert_eq!(
            Grid::crop(-9_000_000_000, 9_000_000_092, 0, 999, 720)
                .unwrap()
                .range(),
            9_000_000_000..9_000_000_092
        );
    }
    #[test]
    fn invalid_or_truncated_sources_cannot_look_like_silence() {
        let (_dir, mut job, _) = file(300);
        let mut cache = Cache::default();
        job.rate = 48000;
        assert!(cache.project(&job).is_err());
        job.rate = 44100;
        job.source.channel = 2;
        assert!(cache.project(&job).is_err());
        job.source.channel = 0;
        job.grid.offset = 4;
        assert!(cache.project(&job).is_err());
        job.guard.store(true, Ordering::Relaxed);
        assert!(cache.project(&job).is_err());
        assert!(Block::new(vec![f32::NAN]).is_err());
    }
}
