// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-03/04/06. Keep drag previews local. One native edit on mouse-up.
mod dense;
pub(super) use dense::Run;
mod objects;
use super::super::AudioRegion;
use super::*;
use crate::ardour::model::Region;
use std::{cell::Cell, rc::Rc};
const HEADER: f32 = 17.;
const AMBER: u32 = 0xffcf66;
const AQUA: u32 = 0x70e2ed;
pub(super) const PRESETS: [(&str, &str); 6] = [
    ("keep", "Текущая"),
    ("linear", "Линия"),
    ("power", "Мощность"),
    ("fast", "Быстро"),
    ("slow", "Медленно"),
    ("symmetric", "S-кривая"),
];
const RAMPS: [usize; 7] = [5, 10, 20, 50, 100, 0, 2];
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Object,
    Smart,
    Range,
    Cut,
    Stretch,
    Draw,
}
#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Editor {
    track: bool,
    id: String,
    others: Vec<String>,
    pub(super) mode: Mode,
    pub(super) range: Option<(i64, i64)>,
    pub(super) curve: Option<curve_selection::Selection>,
    pub(super) selection: selection::Set,
    preset: usize,
    ramp: usize,
}
impl Editor {
    pub(super) fn selected_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.id.as_str())
            .chain(self.others.iter().map(String::as_str))
            .filter(|id| !self.track && !id.is_empty())
    }
    pub fn selected(&self, id: &str) -> bool {
        !self.track && (self.id == id || self.others.iter().any(|k| k == id))
    }
    pub fn clear(&mut self) {
        self.track = false;
        self.id.clear();
        self.others.clear();
        self.clear_times();
    }
    pub(super) fn clear_times(&mut self) {
        self.curve = None;
        self.range = None;
        self.selection = selection::Set::default();
    }
    pub(super) fn select_inside(&mut self, id: &str) {
        self.others.clear();
        self.id = id.to_owned();
    }
    pub(super) fn region_id(&self) -> Option<&str> {
        (!self.track && !self.id.is_empty()).then_some(self.id.as_str())
    }
    pub(super) fn smart(&self) -> bool {
        self.mode == Mode::Smart
    }
    pub(super) fn toggle_smart(&mut self) {
        self.mode(if self.smart() {
            Mode::Object
        } else {
            Mode::Smart
        });
    }
    pub(super) fn cutting(&self) -> bool {
        self.mode == Mode::Cut
    }
    pub(super) fn ranging(&self) -> bool {
        self.mode == Mode::Range
    }
    pub(super) fn drawing(&self) -> bool {
        self.mode == Mode::Draw
    }
    pub(super) fn draws_regions(&self) -> bool {
        self.mode == Mode::Draw && !self.track
    }
    pub(super) fn is_automation(&self) -> bool {
        self.track
    }
    pub fn active(&self, s: &State) -> bool {
        if self.track {
            s.shapes.lanes.contains_key(&self.id)
        } else {
            s.shapes.contains_key(&self.id)
        }
    }
    pub fn status(&self) -> Value {
        json!({"region":if self.track{""}else{self.id.as_str()},"track":if self.track{self.id.as_str()}else{""},"mode":match self.mode{Mode::Object=>"object",Mode::Smart=>"smart",Mode::Range=>"range",Mode::Draw=>"draw",Mode::Cut=>"cut",Mode::Stretch=>"stretch"},
               "curve":self.curve,"range":self.range,"fade":PRESETS[self.preset].0,"ramp_ms":RAMPS[self.ramp]})
    }
    fn mode(&mut self, m: Mode) {
        if self.track && matches!(m, Mode::Object | Mode::Smart | Mode::Cut | Mode::Stretch) {
            self.clear()
        }
        if matches!(m, Mode::Draw | Mode::Range | Mode::Cut) {
            self.others.clear();
        }
        self.mode = m;
        self.clear_times();
    }
}
impl Live {
    pub(super) fn switch_mode(&mut self, m: Mode) {
        // Only the specific active Region FX line accepts a range from R.
        // On regular gain envelopes a leftover interval would open the menu
        // for the whole time range above the point's context menu.
        if self.edit.mode == Mode::Range
            && m == Mode::Draw
            && self.edit.range.is_some()
            && self.edit.curve.is_none()
            && self
                .edit
                .region_id()
                .is_some_and(|id| self.active_region_parameter(id))
        {
            self.edit.mode = m;
            self.edit.others.clear();
        } else {
            self.edit.mode(m);
        }
    }
    pub(super) fn set_tool(&mut self, name: &str) -> Result<(), String> {
        self.switch_mode(match name {
            "smart" => Mode::Smart,
            "object" => Mode::Object,
            "range" => Mode::Range,
            "draw" => Mode::Draw,
            "cut" => Mode::Cut,
            "stretch" => Mode::Stretch,
            _ => return Err(crate::tr("Нет такого инструмента").into()),
        });
        Ok(())
    }
}
impl Editor {
    pub(super) fn can_drag_head(&self) -> bool {
        !self.track && self.range.is_none() && matches!(self.mode, Mode::Object | Mode::Smart)
    }
    fn select(&mut self, id: &str) {
        self.others.clear();
        if self.id != id {
            self.clear_times();
            self.id = id.to_owned();
        }
    }
    pub fn set_range(&mut self, a: i64, b: i64) {
        self.clear();
        self.mode(Mode::Range);
        self.range = (a != b).then_some((a.min(b), a.max(b)));
    }
    pub(super) fn ramp_ms(&self) -> usize {
        RAMPS[self.ramp]
    }
    pub fn lane_range(&self) -> Option<(i64, i64)> {
        self.range.filter(|_| self.id.is_empty())
    }
    pub fn update(&mut self, s: &State) {
        self.others.retain(|id| s.shapes.contains_key(id));
        if self.id.is_empty() && !self.track {
            if self
                .selection
                .timeline
                .is_some_and(|(_, b)| b > s.snap.session.end)
                || self
                    .spans()
                    .iter()
                    .any(|&(_, end)| end > s.snap.session.end)
                || self
                    .selection
                    .lanes
                    .iter()
                    .any(|id| !s.music.console.iter().any(|r| &r.id == id))
            {
                self.clear_times();
            }
            return;
        }
        if self.track && s.shapes.lanes.contains_key(&self.id) {
            return;
        }
        if s.music.clips.iter().any(|c| c.id == self.id) {
            self.others.clear();
            return;
        }
        if let Some(r) = s.regions.iter().find(|r| r.id == self.id) {
            self.range = self
                .range
                .filter(|&(a, b)| a >= r.start && b <= r.start + r.length);
        } else {
            self.clear()
        }
    }
}
#[derive(Clone, Copy)]
enum Kind {
    Move(bool),
    Trim(bool),
    AnchoredTrim(bool),
    Stretch(bool),
    Slip,
    Fade(bool),
    Range,
    Gain,
    Point(Option<usize>),
    Level(i64, i64),
}
// Group lookup is on the paint path for every visible region. Keep
// playlist order as well: equal layers and copy acceptance depend on it.
struct Peers {
    items: Vec<Target>,
    by_id: HashMap<String, usize>,
}
#[derive(Clone)]
pub(super) struct Target {
    peers: Option<Arc<Peers>>,
    pub(super) copy: bool,
    fader: bool,
    rate: u32,
    clock: u64,
    id: String,
    track: String,
    start: i64,
    len: i64,
    offset: i64,
    gain: f32,
    marks: crate::ardour::model::CaptureMarks,
    shape: Arc<clips::Shape>,
    scale: Scale,
}
// Keep paint-order bounds for the narrow gap just beyond the visible
// edge and for a playhead directly on top of a cut. Rebuilt with the list.
type PaintedEdges = Vec<(Target, Bounds<Pixels>)>;
#[derive(Clone, Default)]
pub(super) struct Edges(Rc<std::cell::RefCell<PaintedEdges>>);
impl Edges {
    pub(super) fn take(&self, v: &mut Live, e: &MouseDownEvent) -> bool {
        if e.modifiers.control || e.modifiers.platform || e.modifiers.shift {
            return false;
        }
        let edges = self.0.borrow();
        let Some((src, b)) = Self::pick(&edges, e.position, v.edit.mode) else {
            return false;
        };
        v.start_clip_drag(src, e, (b.origin.y.into(), b.size.height.into()));
        true
    }

    fn pick(
        edges: &PaintedEdges,
        at: Point<Pixels>,
        mode: Mode,
    ) -> Option<&(Target, Bounds<Pixels>)> {
        let x = f32::from(at.x);
        let mut gap = None;
        let mut distance = f32::INFINITY;
        for item @ (src, b) in edges.iter().rev() {
            if at.y < b.top() || at.y >= b.bottom() {
                continue;
            }
            // A painted body occludes the edges below it. A neighbouring
            // region's outside tolerance must not reach into this one.
            if at.x >= b.left() && at.x < b.right() {
                if !src.trimmable(mode) {
                    return None;
                }
                let hit = src.hit(
                    mode,
                    x,
                    f32::from(at.y - b.top()),
                    f32::from(b.size.height),
                    false,
                );
                return matches!(hit, Kind::Trim(_) | Kind::AnchoredTrim(_) | Kind::Fade(_))
                    .then_some(item);
            }
            let left = src.scale.left + src.scale.x(src.start);
            let right = src.scale.left + src.scale.x(src.end());
            let d = (x - left).abs().min((right - x).abs());
            if d <= 1.5 && d < distance && src.trimmable(mode) {
                gap = Some(item);
                distance = d;
            }
        }
        gap
    }
}
impl Target {
    fn end(&self) -> i64 {
        self.start + self.len
    }
    // Pending edits can survive scrolling or zooming until the native
    // snapshot arrives. Reproject with the waveform's current viewport.
    fn at_scale(&self, scale: Scale) -> Self {
        Self {
            scale,
            ..self.clone()
        }
    }

    fn set_peers(&mut self, items: Vec<Target>) {
        let by_id = items
            .iter()
            .enumerate()
            .map(|(i, item)| (item.id.clone(), i))
            .collect();
        self.peers = Some(Arc::new(Peers { items, by_id }));
    }

    fn peers(&self) -> &[Target] {
        self.peers.as_ref().map_or(&[], |p| &p.items)
    }

    fn in_paint_order(&self) -> impl Iterator<Item = &Target> {
        self.peers().iter().chain(std::iter::once(self))
    }

    fn move_delta(
        &self,
        delta: i64,
        (first, end): (i64, i64),
        limit: i64,
        snap: impl Fn(i64) -> i64,
    ) -> i64 {
        // A lane change alone must not quantize an off-grid sync point.
        if delta == 0 {
            return 0;
        }
        let mark = self.shape.sync.unwrap_or(self.start);
        // Keep the entire selection on the timeline (RegionMotionDrag).
        (snap(mark + delta) - mark).clamp(-first, (limit - end).max(-first))
    }

    fn place(&mut self, at: i64, copy: bool, fader: Option<Arc<clips::Curve>>) {
        // Preserve the shared shape (and its rendered FX) on plain moves.
        if self.shape.sync.is_some() || self.shape.fader.is_some() || fader.is_some() {
            let shape = Arc::make_mut(&mut self.shape);
            if let Some(sync) = &mut shape.sync {
                *sync += at - self.start;
            }
            shape.fader = fader.map(|curve| (at, curve));
        }
        self.start = at;
        self.copy = copy;
    }

    fn fade_length(&self, input: bool, t: i64) -> Option<i64> {
        let other = if input {
            if self.shape.out_on {
                self.shape.fade_out.len()
            } else {
                0
            }
        } else if self.shape.in_on {
            self.shape.fade_in.len()
        } else {
            0
        };
        // FadeOutDrag measures from the last sample, not the exclusive end.
        let n = if input {
            t - self.start
        } else {
            self.end() - 1 - t
        };
        // FadeInDrag::finished and FadeOutDrag::finished stop one sample
        // short of the opposite edge. Zero is an explicit bypass command.
        let room = self.len - other;
        if room < 64 {
            return None;
        }
        Some(n.clamp(64, (room - 1).max(64)))
    }

    fn physical_width(&self, frames: i64) -> f64 {
        frames as f64 * f64::from(self.scale.width) * f64::from(self.scale.dpi)
            / self.scale.span as f64
    }

    fn show_grips(&self, mode: Mode, h: f32) -> bool {
        matches!(mode, Mode::Object | Mode::Smart)
            && !self.fader
            && !self.shape.locked
            && self.shape.fade_handles()
            && h >= HEADER + 6.
            && self.physical_width(self.len) >= 20.
    }

    // gtk2_ardour/audio_region_view.cc (Ardour 22ed8656),
    // reset_fade_in_shape_width / reset_fade_out_shape_width.
    // Project the sample at each fade boundary directly: the other end
    // of a long region may be millions of pixels outside the viewport.
    fn grips(&self, origin: f32, h: f32) -> [(f32, f32, Kind); 4] {
        let d = 10. / self.scale.dpi;
        let x = |sample| self.scale.x(sample) + origin;
        let left = x(self.start);
        let right = x(self.end());
        let enter = self.shape.fade_in.len();
        let exit = self.shape.fade_out.len();
        let show_in = self.physical_width(enter) >= 5.;
        let show_out = self.physical_width(exit) >= 5.;
        let mut a = if show_in {
            x(self.start + enter).min(right - d)
        } else {
            left
        };
        let mut b = if show_out {
            x(self.end() - exit) - d
        } else {
            right - d
        };
        b = b.max(left);
        if (a - b).abs() < d {
            // Reserve a separate hit area for each overlapping handle.
            let split = ((a + b + d) * 0.5).max(left + d).min(right - d);
            a = split - d;
            b = split;
        }
        let lower = |input, visible| {
            if visible {
                Kind::AnchoredTrim(input)
            } else {
                Kind::Trim(input)
            }
        };
        [
            (a, 0., Kind::Fade(true)),
            (b, 0., Kind::Fade(false)),
            (left, h - d, lower(true, show_in)),
            (right - d, h - d, lower(false, show_out)),
        ]
    }
    fn trimmable(&self, m: Mode) -> bool {
        matches!(m, Mode::Object | Mode::Smart)
            && !self.fader
            && !self.shape.locked
            && !self.shape.position_locked
    }
    fn trim_width(&self) -> f32 {
        (self.physical_width(self.len) as f32 / self.scale.dpi * 0.25)
            .min((10. / self.scale.dpi).max(7.))
    }
    fn hit(&self, m: Mode, x: f32, y: f32, h: f32, copy: bool) -> Kind {
        let sx = |t| self.scale.x(t) + self.scale.left;
        let left = sx(self.start);
        let right = sx(self.end());
        if !copy && self.show_grips(m, h) {
            let d = 10. / self.scale.dpi;
            for (u, v, kind) in self.grips(self.scale.left, h) {
                if (u..u + d).contains(&x) && (v..v + d).contains(&y) {
                    return kind;
                }
            }
        }
        // Keep the entire edge draggable, including the caption and the
        // upper half of a smart-tool lane. Only the actual corner grips win.
        if self.trimmable(m) && !copy && (x - left).min(right - x) < self.trim_width() {
            return Kind::Trim(x - left < right - x);
        }
        if y < HEADER && !self.fader && m == Mode::Smart && !copy {
            return Kind::Range;
        }
        if y < HEADER && !self.fader && !matches!(m, Mode::Range | Mode::Stretch) {
            return Kind::Move(copy);
        }
        match m {
            Mode::Range => Kind::Range,
            Mode::Cut => Kind::Move(false),
            Mode::Stretch => Kind::Stretch(x < (left + right) * 0.5),
            Mode::Draw => {
                let pts = &self.shape.env.points;
                let near = pts.iter().enumerate().find(|(_, (t, g))| {
                    let py = point_y(*g, h);
                    (x - sx(self.start + *t)).abs() <= 5. && (y - py).abs() <= 6.
                });
                Kind::Point(near.map(|(i, _)| i))
            }
            Mode::Object | Mode::Smart => {
                let from = left
                    + (if self.shape.in_on {
                        sx(self.start + self.shape.fade_in.len()) - left
                    } else {
                        0.
                    })
                    .max(0.);
                let to = right
                    - (if self.shape.out_on {
                        right - sx(self.end() - self.shape.fade_out.len())
                    } else {
                        0.
                    })
                    .max(0.);
                // Ctrl selects/copies through a fade, including on short regions.
                // The center of a short take must still be a move target.
                if !copy
                    && self.show_grips(m, h)
                    && right - left > 18.
                    && y <= HEADER + 15.
                    && h > HEADER + 30.
                    && ((x - from).abs().min((x - to).abs()) <= 7.
                        || (x - left).min(right - x) < 9.)
                {
                    Kind::Fade(if (x - left).min(right - x) < 9. {
                        x - left < right - x
                    } else {
                        (x - from).abs() < (x - to).abs()
                    })
                } else if m == Mode::Smart && y < (h + HEADER) * 0.5 && !copy {
                    Kind::Range
                } else {
                    Kind::Move(copy)
                }
            }
        }
    }
}
fn point_y(g: f64, h: f32) -> f32 {
    HEADER + 4. + (1. - clips::position(g).clamp(0., 1.) as f32) * (h - HEADER - 8.).max(1.)
}
fn lane_fader(s: &State, id: &str) -> Option<Arc<clips::Curve>> {
    s.shapes
        .lanes
        .get(id)
        .filter(|lane| lane.enabled && !lane.curve.points.is_empty())
        .map(|lane| lane.curve.clone())
}

pub(super) struct Drag {
    group: Option<objects::Group>,
    src: Target,
    previous: Editor,
    previous_route: String,
    original: i64,
    original_row: ListOffset,
    kind: Kind,
    pending: Option<rulers::points::Pending>,
    axis: rulers::points::Axis,
    fixed_time: bool,
    origin: Point<Pixels>,
    anchor: i64,
    pub(super) at: Point<Pixels>,
    top: f32,
    height: f32,
    limit: i64,
    preview: Target,
    command: Option<Value>,
    stroke: stroke::Stroke,
    held: bool,
    note: String,
    magnet: Option<rulers::Magnet>,
    revision: u64,
}
impl Drag {
    pub(super) fn cancel(self, v: &mut Live) {
        v.selected = self.previous_route;
        v.edit = self.previous;
        v.camera.scroll(self.original);
        v.scroll.scroll_to(self.original_row);
    }
    pub(super) fn vertical_move(&self) -> bool {
        matches!(self.kind, Kind::Move(_)) && self.moved()
    }
    pub(super) fn edge_pointer(&self) -> Option<Pixels> {
        (matches!(
            self.kind,
            Kind::Move(_)
                | Kind::Range
                | Kind::Trim(_)
                | Kind::Stretch(_)
                | Kind::AnchoredTrim(_)
                | Kind::Fade(_)
                | Kind::Slip
        ) && self.moved())
        .then_some(self.at.x)
    }
    pub(super) fn pan(&mut self, start: i64) {
        self.src.scale.start = start;
    }
    fn moved(&self) -> bool {
        f32::from(self.at.x - self.origin.x).abs() >= 2.
            || f32::from(self.at.y - self.origin.y).abs() >= 2.
    }
    fn calculate(&mut self, edit: &mut Editor, finish: bool) {
        let s = &self.src;
        let moved = self.moved();
        let dst = &mut self.preview;
        *dst = s.clone();
        let first = self.anchor;
        let raw = s.scale.time(self.at.x);
        let snap = |t| self.magnet.as_ref().map_or(t, |step| step.snap(t, s.scale));
        let t = snap(raw);
        self.command = None;
        self.note.clear();
        if raw == first
            && matches!(
                self.kind,
                Kind::Trim(_) | Kind::AnchoredTrim(_) | Kind::Fade(_) | Kind::Slip
            )
        {
            return;
        }
        if !moved && !matches!(self.kind, Kind::Point(None)) {
            return;
        }
        let mut cmd = match self.kind {
            Kind::Move(copy) => {
                let span = self
                    .group
                    .as_ref()
                    .map_or((s.start, s.end()), objects::Group::span);
                let delta = if self.fixed_time { 0 } else { raw - first };
                let at = s.start + s.move_delta(delta, span, self.limit, snap);
                if self.group.is_some() {
                    // relocate_group projects every member, including the focus.
                    dst.start = at;
                } else {
                    dst.place(at, copy, s.shape.fader.as_ref().map(|(_, f)| f.clone()));
                }
                self.note = crate::i18n::message(
                    "{}  {at}   ·   {:+} отсч.",
                    &[
                        format_args!(
                            "{}",
                            if copy {
                                crate::tr("Копия")
                            } else {
                                crate::tr("Начало")
                            }
                        ),
                        format_args!("{at}"),
                        format_args!("{:+}", at - s.start),
                    ],
                );
                json!({"op":if copy{"clip.copy"}else{"clip.move"},"at":at})
            }
            Kind::Stretch(fixed_end) => {
                let length = if fixed_end { s.end() - t } else { t - s.start };
                self.note = crate::i18n::message(
                    "Длительность   {length} отсч.    {:.3}%",
                    &[
                        format_args!("{length}"),
                        format_args!("{:.3}", 100. * length as f64 / s.len as f64),
                    ],
                );
                if length > 0 {
                    self.command = Some(json!({"length":length}));
                }
                return;
            }
            Kind::Slip => {
                let offset = (s.offset + first - raw).clamp(0, (s.shape.limit - s.len).max(0));
                dst.offset = offset;
                if let Some(sync) = &mut Arc::make_mut(&mut dst.shape).sync {
                    *sync += s.offset - offset;
                }
                self.note = crate::i18n::message(
                    "Источник   {offset}   ·   {:+} отсч.",
                    &[
                        format_args!("{offset}"),
                        format_args!("{:+}", offset - s.offset),
                    ],
                );
                json!({"op":"clip.slip","offset":offset})
            }
            Kind::Trim(left) | Kind::AnchoredTrim(left) => {
                if s.len < 64 {
                    return;
                }
                let preserve = matches!(self.kind, Kind::AnchoredTrim(_));
                let t = if preserve {
                    // This gesture uses pointer displacement, not the
                    // pointer's absolute coordinate inside the lower handle.
                    if left {
                        snap(s.start + raw - first).min(s.start + s.shape.fade_in.len() - 1)
                    } else {
                        snap(s.end() + raw - first).max(s.end() - s.shape.fade_out.len() + 1)
                    }
                } else {
                    // Preserve the grab offset inside the hit area.
                    snap((if left { s.start } else { s.end() }) + raw - first)
                };
                let a = if left {
                    t.clamp((s.start - s.offset).max(0), s.end() - 64)
                } else {
                    s.start
                };
                let max = (s.start + s.shape.limit - s.offset).min(self.limit);
                let b = if left {
                    s.end()
                } else {
                    t.clamp(s.start + 64, max.max(s.start + 64))
                };
                dst.start = a;
                dst.len = b - a;
                dst.offset += a - s.start;
                let sh = Arc::make_mut(&mut dst.shape);
                if let Some((origin, _)) = &mut sh.fader {
                    *origin = a;
                }
                if dst.len < s.len {
                    fades::trim(sh, dst.len, s.clock, s.rate);
                }
                if preserve {
                    let len = if left {
                        s.shape.fade_in.len() + s.start - a
                    } else {
                        s.shape.fade_out.len() + b - s.end()
                    };
                    if len < 1 || len >= b - a {
                        return;
                    }
                    fades::project(sh, left, len, "keep", s.clock, s.rate);
                }
                let curve = &s.shape.env;
                let left = a - s.start;
                let right = b - s.start;
                let mut pts = vec![(0, curve.at(left))];
                pts.extend(
                    curve
                        .points
                        .iter()
                        .filter(|p| left < p.0 && p.0 < right)
                        .map(|p| (p.0 - left, p.1)),
                );
                pts.push((b - a, curve.at(right)));
                Arc::make_mut(&mut sh.env).knots.clear();
                Arc::make_mut(&mut sh.env).points = pts;
                self.note = crate::i18n::message(
                    "{a} … {b}   ·   {} отсч.",
                    &[
                        format_args!("{a}"),
                        format_args!("{b}"),
                        format_args!("{}", b - a),
                    ],
                );
                json!({"op":if preserve{"clip.trim_fade"}else{"clip.trim"},"start":a,"end":b})
            }
            Kind::Fade(input) => {
                let Some(len) = s.fade_length(input, t) else {
                    self.note = crate::tr("Недостаточно места для фейда").into();
                    return;
                };
                let sh = Arc::make_mut(&mut dst.shape);
                let edge = if input { "in" } else { "out" };
                fades::project(sh, input, len, PRESETS[edit.preset].0, s.clock, s.rate);
                self.note = crate::i18n::message(
                    "{}   ·   {len} отсч.",
                    &[
                        format_args!(
                            "{}",
                            if input {
                                crate::tr("Фейд входа")
                            } else {
                                crate::tr("Фейд выхода")
                            }
                        ),
                        format_args!("{len}"),
                    ],
                );
                json!({"op":"clip.fade","edge":edge,"shape":PRESETS[edit.preset].0,"length":len})
            }
            Kind::Range => {
                let first = first.clamp(0, self.limit);
                let b = t.clamp(0, self.limit);
                if !s.fader {
                    if first.min(b) < s.start || first.max(b) > s.end() {
                        edit.id.clear()
                    } else {
                        edit.select(&s.id)
                    }
                }
                edit.range = (b.abs_diff(first) >= 2).then_some((first.min(b), first.max(b)));
                self.note = crate::i18n::message(
                    "Выделено   ·   {} отсч.",
                    &[format_args!("{}", b.abs_diff(first))],
                );
                return;
            }
            Kind::Level(start, end) => {
                let db = (f32::from(self.origin.y - self.at.y) * 2.)
                    .round()
                    .clamp(-600., 240.)
                    / 10.;
                if db == 0. {
                    return;
                }
                let curve = &s.shape.env;
                let ramp = (s.rate as f64 * RAMPS[edit.ramp] as f64 / 1000.).round() as i64;
                let sh = Arc::make_mut(&mut dst.shape);
                sh.enabled = true;
                sh.env = Arc::new(curve.lift(
                    start - s.start,
                    end - s.start,
                    ramp,
                    f64::from(db),
                    if s.fader { s.len } else { curve.len() },
                ));
                self.note =
                    crate::i18n::message("Диапазон    {db:+.1} dB", &[format_args!("{db:+.1}")]);
                json!({"op":"clip.range","start":start,"end":end,"db":db,"ramp_ms":RAMPS[edit.ramp]})
            }
            Kind::Gain => {
                let db = (f32::from(self.origin.y - self.at.y) * 2.).round() / 10.;
                dst.gain = (s.gain * 10f32.powf(db / 20.)).clamp(-16., 16.);
                self.note = crate::i18n::message(
                    "Регион   {:+.1} dB",
                    &[format_args!("{:+.1}", 20. * dst.gain.abs().log10())],
                );
                json!({"op":"clip.gain","gain":dst.gain})
            }
            Kind::Point(index) => {
                let sh = Arc::make_mut(&mut dst.shape);
                sh.enabled = true;
                let curve = Arc::make_mut(&mut sh.env);
                let y = f32::from(self.at.y) - self.top;
                let mut g = clips::gain(f64::from(
                    (1. - (y - HEADER - 4.) / (self.height - HEADER - 8.).max(1.)).clamp(0., 1.),
                ))
                .min(curve.upper);
                let mut at = (t - s.start).clamp(0, s.len.saturating_sub(1).max(0));
                curve.knots.clear();
                if index.is_none() && (moved || self.stroke.len() > 1) {
                    let start = (snap(first) - s.start).clamp(0, s.len.saturating_sub(1).max(0));
                    let y0 = f32::from(self.origin.y) - self.top;
                    let g0 = clips::gain(f64::from(
                        (1. - (y0 - HEADER - 4.) / (self.height - HEADER - 8.).max(1.))
                            .clamp(0., 1.),
                    ))
                    .min(curve.upper);
                    if self.stroke.push((start, g0), (at, g)) {
                        // draw_curve builds a fresh list. Envelope and gain
                        // descriptors both use linear amplitude for its guards.
                        let end = if s.fader {
                            s.len
                        } else {
                            s.len.min(curve.len())
                        };
                        self.stroke.preview(&mut curve.points, end, 64, |pair, at| {
                            fx_lane::eval(pair, at, false, 1.)
                        });
                        self.note = crate::i18n::message(
                            "Карандаш   ·   {} точек    {:+.1} dB",
                            &[
                                format_args!("{}", self.stroke.len()),
                                format_args!("{:+.1}", 20. * g.log10()),
                            ],
                        );
                        if finish {
                            let mut cmd = self.stroke.command(if s.fader {
                                "automation.draw"
                            } else {
                                "clip.draw"
                            });
                            cmd[if s.fader { "track" } else { "region" }] = json!(s.id);
                            self.command = Some(cmd);
                        }
                        return;
                    }
                }
                let points = &mut curve.points;
                let from = if let Some(i) = index {
                    let (from, old) = points[i];
                    let dy = f32::from(self.at.y - self.origin.y);
                    self.axis.motion(f32::from(self.at.x - self.origin.x), dy);
                    g = if self.axis == rulers::points::Axis::Time {
                        old
                    } else {
                        clips::gain(self.axis.level(
                            clips::position(old),
                            dy,
                            self.height - HEADER - 8.,
                        ))
                        .min(curve.upper)
                    };
                    at = if self.axis == rulers::points::Axis::Level
                        || (!s.fader && (i == 0 || i + 1 == points.len()))
                    {
                        from
                    } else {
                        let lo = if i == 0 { 0 } else { points[i - 1].0 + 1 };
                        let hi = points.get(i + 1).map_or(s.len, |p| p.0 - 1);
                        (snap(s.start + from + raw - first) - s.start).clamp(lo, hi.max(lo))
                    };
                    points.remove(i);
                    from
                } else {
                    at
                };
                if self.held && index.is_none() {
                    let base = points.first().map_or(g, |p| p.1);
                    fx_lane::hold(points, at, g, base);
                    self.note = crate::i18n::message(
                        "Ступень   {at}    {:+.1} dB",
                        &[
                            format_args!("{at}"),
                            format_args!("{:+.1}", 20. * g.log10()),
                        ],
                    );
                    json!({"op":"clip.step","at":at,"gain":g})
                } else {
                    match points.binary_search_by_key(&at, |p| p.0) {
                        Ok(i) => points[i].1 = g,
                        Err(i) => points.insert(i, (at, g)),
                    }
                    self.note = crate::i18n::message(
                        "Точка    {at}    {:+.1} dB",
                        &[
                            format_args!("{at}"),
                            format_args!("{:+.1}", 20. * g.log10()),
                        ],
                    );
                    json!({"op":"clip.point","from":from,"at":at,"gain":g})
                }
            }
        };
        if s.fader {
            cmd["track"] = json!(s.id);
            cmd["op"] = json!(cmd["op"].as_str().unwrap().replace("clip.", "automation."));
        } else {
            cmd["region"] = json!(s.id);
        }
        self.command = Some(cmd);
    }
}
impl Live {
    pub(super) fn stretch_span(&self, track: &str) -> Option<(i64, i64)> {
        let Gesture::Clip(d) = self.gesture.as_ref()? else {
            return None;
        };
        let Kind::Stretch(left) = d.kind else {
            return None;
        };
        if d.src.track != track {
            return None;
        }
        let len = d.command.as_ref()?["length"].as_i64()?;
        let start = if left { d.src.end() - len } else { d.src.start };
        Some((start, start + len))
    }
    pub(super) fn preview_extent(&self) -> Option<(i64, i64)> {
        if self.edit.range.is_some() {
            return None;
        }
        let shape = if let Some(Gesture::Clip(d)) = &self.gesture {
            &d.preview
        } else {
            self.pending_move.as_ref().or(self.pending_shape.as_ref())?
        };
        if shape.fader
            || !self.edit.selected(&shape.id)
            || shape.peers().len() != self.edit.others.len()
        {
            return None;
        }
        Some(
            shape
                .peers()
                .iter()
                .fold((shape.start, shape.end()), |(a, b), t| {
                    (a.min(t.start), b.max(t.end()))
                }),
        )
    }
    pub(super) fn moving_target(&self) -> Option<&Target> {
        if let Some(Gesture::Clip(d)) = &self.gesture
            && matches!(d.kind, Kind::Move(_))
            && d.command.is_some()
        {
            return Some(&d.preview);
        }
        self.pending_move.as_ref()
    }
    pub(super) fn clip_target(
        &self,
        r: &Region,
        s: &State,
        track: &str,
        scale: Scale,
        original: bool,
    ) -> Option<Target> {
        if let Some(Gesture::Clip(d)) = &self.gesture
            && !original
            && let Some(part) = d.preview.find(&r.id)
        {
            return Some(part.at_scale(scale));
        }
        if let Some(p) = self.pending_move.as_ref().or(self.pending_shape.as_ref())
            && !original
            && let Some(part) = p.find(&r.id)
        {
            return Some(part.at_scale(scale));
        }
        let mut shape = s.shapes.get(&r.id)?.clone();
        if let Some(Gesture::Clip(d)) = &self.gesture
            && d.src.fader
            && d.src.id == track
            && d.command.is_some()
        {
            Arc::make_mut(&mut shape).fader =
                Some((s.model.start(r) as i64, d.preview.shape.env.clone()));
        }
        Some(Target {
            peers: None,
            copy: false,
            fader: false,
            rate: s.model.rate,
            clock: s.model.clock,
            id: r.id.clone(),
            track: track.into(),
            start: s.model.start(r) as i64,
            len: r.frames as i64,
            offset: r.offset as i64,
            gain: r.state.gain,
            marks: s.model.capture_marks(&shape.sources),
            shape,
            scale,
        })
    }
    fn start_clip_drag(&mut self, src: &Target, e: &MouseDownEvent, bounds: (f32, f32)) {
        if !src.fader
            && self.edit.draws_regions()
            && self.begin_region_line(&src.id, src.scale, (src.start, src.len), bounds, e)
        {
            return;
        }
        let sample = src.scale.time(e.position.x);
        if e.button == MouseButton::Right
            && self.selected_lane(&src.track)
            && self.activate_interval(sample)
        {
            self.selection_popup(e.position);
            return;
        }
        if self.edit.mode == Mode::Cut && e.button == MouseButton::Left && !src.fader {
            let at = self.snap_pointer(src.scale, e.position.x, e.modifiers.alt);
            if src.shape.locked {
                self.status = crate::tr("Регион защищён").into();
            } else if !(src.start + 64..=src.end() - 64).contains(&at) {
                self.status =
                    crate::tr("Оставьте минимум 64 отсчёта по обе стороны разреза").into();
            } else {
                self.selected = src.track.clone();
                self.edit.clear();
                self.send(Action::Clip(
                    json!({"op":"clip.split","region":src.id,"at":at}),
                ));
            }
            return;
        }
        let mut hit = src.hit(
            self.edit.mode,
            f32::from(e.position.x),
            f32::from(e.position.y) - bounds.0,
            bounds.1,
            e.modifiers.control || e.modifiers.platform,
        );
        let middle = e.button == MouseButton::Middle;
        if middle && !matches!(hit, Kind::Point(Some(_))) {
            if src.fader || !matches!(self.edit.mode, Mode::Object | Mode::Smart) {
                return;
            }
            hit = Kind::Move(e.modifiers.control || e.modifiers.platform);
        } else if e.button == MouseButton::Left
            && matches!(hit, Kind::Move(true))
            && f32::from(e.position.y) - bounds.0 < 5.
            && !src.fader
        {
            hit = Kind::Slip;
        }
        if e.button == MouseButton::Left
            && !src.fader
            && matches!(hit, Kind::Range)
            && (e.modifiers.control
                || e.modifiers.platform
                || self.edit.selection.multiple()
                || self.edit.region_id() != Some(src.id.as_str())
                || self.edit.range.is_none())
        {
            self.start_range(
                &src.track,
                src.scale,
                e,
                None,
                Some((src.id.clone(), src.start, src.end())),
            );
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let previous = self.edit.clone();
        let previous_route = self.selected.clone();
        let point_range = previous.range.filter(|_| self.selected_lane(&src.track));
        self.edit.curve = None;
        self.edit.track = src.fader;
        self.selected = src.track.clone();
        let is_object = !src.fader && matches!(hit, Kind::Move(_) | Kind::Stretch(_));
        let in_set = previous.selected(&src.id) && previous.range.is_none();
        if is_object && (in_set || matches!(hit, Kind::Move(true))) {
            if !in_set && previous.others.len() >= 255 {
                self.selected = previous_route;
                self.edit = previous;
                self.status = crate::tr("Выберите до 256 регионов").into();
                return;
            }
            self.edit.focus_member(&src.id);
        } else {
            self.edit.select(&src.id);
        }
        if is_object
            && src.shape.rgroup > 1
            && src.shape.rgroup & 1 != 0
            && let Err(msg) = Self::expand_groups(s, &mut self.edit)
        {
            self.selected = previous_route;
            self.edit = previous;
            self.status = msg.into();
            return;
        }
        if e.button == MouseButton::Left
            && e.click_count == 2
            // X11 counts a rapid click on a neighbouring short region as
            // a double click. Only open properties on the same target.
            && previous.region_id() == Some(src.id.as_str())
            && !src.fader
            && matches!(hit, Kind::Move(false))
            && matches!(self.edit.mode, Mode::Object | Mode::Smart)
            && !e.modifiers.shift
            && !e.modifiers.alt
        {
            self.open_properties(e.position);
            return;
        }
        if middle && e.modifiers.shift && !matches!(hit, Kind::Point(Some(_))) {
            self.send(Action::Clip(json!({"op":"clip.layer","region":src.id,"direction":if e.modifiers.alt{"down"}else{"up"}})));
            return;
        }
        let x = f32::from(e.position.x);
        let t = sample.clamp(src.start, src.end());
        let mut kind = hit;
        // In Ardour the whole shaded crossfade is a context target.
        if e.button == MouseButton::Right
            && !src.fader
            && src.shape.fade_handles()
            && matches!(self.edit.mode, Mode::Object | Mode::Smart)
        {
            for (input, enabled, len, dist) in [
                (
                    true,
                    src.shape.in_on,
                    src.shape.fade_in.len(),
                    t - src.start,
                ),
                (
                    false,
                    src.shape.out_on,
                    src.shape.fade_out.len(),
                    src.end() - t,
                ),
            ] {
                if enabled && dist < len && src.physical_width(len) >= 5. {
                    self.fade_menu(input, e.position);
                    return;
                }
            }
        }
        if e.button == MouseButton::Right
            && let Kind::Trim(input) = kind
            && src.shape.fade_handles()
        {
            self.fade_menu(input, e.position);
            return;
        }
        if let Kind::Fade(input) = kind {
            if e.button == MouseButton::Right {
                self.fade_menu(input, e.position);
                return;
            }
            if e.click_count == 2 {
                self.crossfade(input);
                return;
            }
        }
        if e.button == MouseButton::Right && !src.fader && !matches!(kind, Kind::Point(Some(_))) {
            self.menus.begin(true, e.position);
            self.menu = Some(7);
            self.menu_sample = Some(
                self.snap_pointer(src.scale, e.position.x, e.modifiers.alt)
                    .clamp(src.start, src.end()),
            );
            self.menu_at = e.position;
            self.floating = None;
            return;
        }
        if !matches!(kind, Kind::Range)
            && (src.shape.locked || s.snap.session.transport.rolling || s.punch.is_some())
        {
            if e.button == MouseButton::Left {
                self.send(Action::Seek(t));
            }
            return;
        }
        let mut pending = None;
        if let Kind::Point(Some(i)) = kind
            && (e.button == MouseButton::Right || e.click_count == 2)
        {
            let env = &src.shape.env;
            let (target, label) = if src.fader {
                (
                    json!({"op":"automation.points","track":src.id}),
                    crate::tr("Фейдер"),
                )
            } else {
                (
                    json!({"op":"clip.points","region":src.id}),
                    crate::tr("Огибающая региона"),
                )
            };
            let panel = rulers::points::Pending::new(
                target,
                label.into(),
                env.points.iter().map(|p| p.0).collect(),
                i,
                env.points[i].1,
                (0., env.upper),
                true,
                false,
                src.start,
                src.len,
                point_range,
                e,
            );
            if e.button == MouseButton::Right {
                panel.present(self);
                return;
            }
            pending = Some(panel);
        }
        if e.button == MouseButton::Right {
            return;
        }
        // Include the gap tolerance in the grab offset. Clamping it to the
        // region would shift the trim by up to 1.5 logical pixels.
        let mut anchor = if matches!(
            kind,
            Kind::Move(_) | Kind::Trim(_) | Kind::AnchoredTrim(_) | Kind::Slip | Kind::Fade(_)
        ) {
            sample
        } else {
            t
        };
        if matches!(self.edit.mode, Mode::Range | Mode::Smart)
            && matches!(kind, Kind::Range | Kind::Move(false))
            && let Some((a, b)) = self.edit.range
            && let Some((_, fixed)) = [(a, b), (b, a)]
                .into_iter()
                .find(|&(edge, _)| (src.scale.x(edge) + src.scale.left - x).abs() <= 3.5)
        {
            kind = Kind::Range;
            anchor = fixed;
        } else if matches!(kind, Kind::Range) {
            anchor = self.snap_pointer(src.scale, e.position.x, e.modifiers.alt);
            if let Some((a, b)) = self.edit.range
                && (a..b).contains(&t)
                && !e.modifiers.shift
            {
                kind = Kind::Level(a, b);
            } else if !src.fader {
                self.edit = previous;
                self.selected = previous_route;
                self.start_range(
                    &src.track,
                    src.scale,
                    e,
                    None,
                    Some((src.id.clone(), src.start, src.end())),
                );
                return;
            } else {
                self.edit.range = None;
            }
        } else if matches!(kind, Kind::Move(false)) && e.modifiers.shift && !middle {
            kind = Kind::Gain;
        }
        let group = if matches!(kind, Kind::Move(_)) && !self.edit.others.is_empty() {
            self.group()
        } else {
            None
        };
        self.gesture = Some(Gesture::Clip(Box::new(Drag {
            group,
            src: src.clone(),
            previous,
            previous_route,
            original: src.scale.start,
            original_row: self.scroll.logical_scroll_top(),
            preview: src.clone(),
            kind,
            pending,
            axis: rulers::points::Axis::new(e, self.views.current.lock_time),
            fixed_time: self.views.current.lock_time || middle,
            top: bounds.0,
            height: bounds.1,
            origin: e.position,
            anchor,
            at: e.position,
            limit: s.snap.session.end,
            command: None,
            held: !e.modifiers.shift && (e.modifiers.control || e.modifiers.platform),
            stroke: stroke::Stroke::new(e.modifiers.control || e.modifiers.platform),
            note: String::new(),
            magnet: self
                .views
                .current
                .timing
                .magnet(s, e.modifiers.alt, &self.anchors),
            revision: s.snap.version.revision,
        })));
    }
    pub(super) fn clip_drag(&mut self, d: &mut Drag, at: Point<Pixels>, finish: bool) {
        if self.state.as_ref().is_none_or(|s| {
            s.snap.version.revision != d.revision || s.snap.session.transport.rolling
        }) {
            return;
        }
        d.at = at;
        if d.moved() {
            d.pending = None;
        }
        if finish && let Some(panel) = d.pending.take() {
            panel.present(self);
            return;
        }
        if !d.src.fader
            && let Some(viewport) = self.last_timeline
        {
            // The camera may have panned just before this frame is drawn.
            // Keep the grab sample fixed while mapping motion in the new view.
            d.src.scale = Scale {
                start: self.camera.start,
                ..viewport
            };
        }
        d.calculate(&mut self.edit, finish);
        if let Kind::Stretch(fixed_end) = d.kind {
            if finish {
                if !d.moved() {
                    self.open_timefx(false, None);
                } else if let Some(len) = d.command.as_ref().and_then(|v| v["length"].as_i64()) {
                    self.open_timefx(false, Some((len, fixed_end)));
                } else {
                    self.status = crate::tr("Длительность должна быть положительной").into();
                }
            }
            return;
        }
        if let Kind::Move(copy) = d.kind
            && d.command.is_some()
        {
            let Some(s) = self.state.as_ref() else { return };
            let bounds = self.scroll.viewport_bounds();
            if finish && (at.y < bounds.top() || at.y >= bounds.bottom()) {
                self.status = crate::tr("Перенос отменён").into();
                return;
            }
            let y =
                at.y.clamp(bounds.top(), (bounds.bottom() - px(1.)).max(bounds.top()));
            let route = self
                .lane_ids(s)
                .into_iter()
                .enumerate()
                .find(|(i, _)| {
                    self.scroll
                        .bounds_for_item(*i)
                        .is_some_and(|b| b.top() <= y && y < b.bottom())
                })
                .map(|(_, id)| id);
            let Some(id) = route.filter(|id| s.model.tracks.iter().any(|t| t.id == *id)) else {
                d.command = None;
                d.preview = d.src.clone();
                self.status = crate::tr("Перетащите регион на звуковую дорожку").into();
                return;
            };
            if !copy && id == d.src.track && d.preview.start == d.src.start {
                d.command = None;
                d.preview = d.src.clone();
                return;
            }
            if !self.edit.others.is_empty() {
                let delta = d.preview.start - d.src.start;
                d.command = d
                    .group
                    .as_ref()
                    .and_then(|g| self.relocate_group(g, &mut d.preview, &id, delta, copy));
                if d.command.is_none() {
                    d.preview = d.src.clone();
                    self.status =
                        crate::tr("Вся группа должна поместиться на доступных аудиодорожках")
                            .into();
                    return;
                }
            } else if id != d.src.track {
                d.preview.track = id.clone();
                d.preview.place(d.preview.start, copy, lane_fader(s, &id));
                d.command = Some(
                    json!({"op":"clip.transfer","track":id,"region":d.src.id,"at":d.preview.start,"copy":copy}),
                );
            }
            if finish && !self.waiting && !self.offline && !self.failed && !self.closing {
                self.pending_move = Some(d.preview.clone());
            }
        }
        if finish {
            if let Some(cmd) = d.command.take() {
                if matches!(
                    d.kind,
                    Kind::Trim(_) | Kind::AnchoredTrim(_) | Kind::Slip | Kind::Fade(_)
                ) && !self.waiting
                    && !self.offline
                    && !self.failed
                    && !self.closing
                    && !d.src.fader
                {
                    self.pending_shape = Some(d.preview.clone());
                }
                self.send(Action::Clip(cmd));
            } else if !d.moved() && !matches!(d.kind, Kind::Point(_)) {
                if matches!(d.kind, Kind::Move(_) | Kind::Gain) {
                    let ctrl = matches!(d.kind, Kind::Move(true));
                    let extend = matches!(d.kind, Kind::Gain);
                    self.object_click(d, ctrl, extend);
                    return;
                }
                self.edit.clear_times();
                self.send(Action::Seek({
                    let t = d.src.scale.time(at.x);
                    d.magnet
                        .as_ref()
                        .map_or(t, |step| step.snap(t, d.src.scale))
                        .clamp(d.src.start, d.src.end())
                }));
            }
        }
    }
}

impl Target {
    pub(super) fn project<'a>(&self, r: &'a Region) -> std::borrow::Cow<'a, Region> {
        if self.len == r.frames as i64
            && self.offset == r.offset as i64
            && r.state.gain == self.gain
        {
            std::borrow::Cow::Borrowed(r)
        } else {
            let mut out = r.clone();
            out.offset = self.offset as u64;
            out.frames = self.len as u64;
            out.state.gain = self.gain;
            std::borrow::Cow::Owned(out)
        }
    }
    pub(super) fn accept(&self, live: &mut Live, s: &State) {
        if self.copy {
            let Some(old) = live.state.as_ref() else {
                return;
            };
            let mut ids = Vec::new();
            for dst in self.in_paint_order() {
                let Some(new) = s.regions.iter().find(|r| {
                    r.track_id == dst.track
                        && r.start == dst.start
                        && r.length == dst.len
                        && r.offset == dst.offset
                        && !old.shapes.contains_key(&r.id)
                        && !ids.contains(&r.id)
                        && s.shapes
                            .get(&r.id)
                            .is_some_and(|h| h.sources == dst.shape.sources)
                }) else {
                    return;
                };
                live.waves.seed_copy(&dst.id, &new.id);
                ids.push(new.id.clone());
            }
            live.selected = self.track.clone();
            live.edit.focus_objects(ids);
        } else if let Some(r) = s.regions.iter().find(|r| r.id == self.id) {
            live.selected = r.track_id.clone();
        }
    }
    fn find(&self, id: &str) -> Option<&Target> {
        if self.id == id {
            Some(self)
        } else {
            let peers = self.peers.as_ref()?;
            Some(&peers.items[*peers.by_id.get(id)?])
        }
    }
    pub(super) fn is_original(&self, id: &str) -> bool {
        self.copy && self.find(id).is_some()
    }
    pub(super) fn project_layer(&self, track: &str, s: &State, visible: &mut Vec<(u32, usize)>) {
        if !self.copy {
            visible.retain(|(_, idx)| self.find(&s.model.regions[*idx].id).is_none());
        }
        for item in self.in_paint_order() {
            if item.track == track
                && let Some(i) = s.region_index.row(&item.id)
            {
                visible.push((u32::MAX, i));
            }
        }
    }
    pub(super) fn start(&self) -> i64 {
        self.start
    }
    pub(super) fn xrun_count(&self) -> usize {
        self.marks.visible(self.offset, self.len).len()
    }
    pub(super) fn shape(&self) -> Arc<clips::Shape> {
        self.shape.clone()
    }
    pub(super) fn attach(
        self,
        body: Div,
        edit: &Editor,
        gaps: Option<Arc<[(i64, i64)]>>,
        edges: Option<Edges>,
        region_line: Option<Arc<region_line::Line>>,
        cx: &Context<Live>,
    ) -> Div {
        // In track mode the lane owns gestures, including gaps between regions.
        let selected = edit.selected(&self.id) && !self.fader;
        let bypass = edit.track && !self.fader && edit.id == self.track;
        let mode = edit.mode;
        let range = edit.range.filter(|_| edit.id == self.id);
        let bounds = Rc::new(Cell::new((0f32, 1f32)));
        let mut body = body;
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .filter(|_| !bypass)
        {
            let target = self.clone();
            let seen = bounds.clone();
            body = body.on_mouse_down(
                button,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.start_clip_drag(&target, e, seen.get());
                    cx.notify();
                }),
            );
        }
        if mode == Mode::Stretch && !bypass {
            body = body.cursor_col_resize();
        }
        if mode == Mode::Cut && !bypass {
            body = body.cursor(CursorStyle::Crosshair);
        }
        if mode == Mode::Smart && !bypass {
            body = body.cursor_move().child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(relative(0.5))
                    .cursor(CursorStyle::IBeam),
            );
        }
        if !bypass && self.trimmable(mode) {
            let band = self.trim_width();
            let start = self.scale.x(self.start);
            let end = self.scale.x(self.end());
            for (edge, x) in [(true, start), (false, end)] {
                if (0.0..=self.scale.width).contains(&x) {
                    body = body.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .when(edge, |d| d.left_0())
                            .when(!edge, |d| d.right_0())
                            .w(px(band))
                            .cursor_col_resize()
                            .hover(|d| d.bg(rgba(0xffffff21))),
                    );
                }
            }
        }
        let src = self;
        body.child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let h = f32::from(b.size.height);
                    let width = f32::from(b.size.width);
                    bounds.set((b.origin.y.into(), h));
                    if !bypass && let Some(edges) = &edges {
                        edges.0.borrow_mut().push((src.clone(), b));
                    }
                    if width < 1. || h < HEADER + 6. {
                        return;
                    }
                    let xy = |x: f32, y: f32| b.origin + point(px(x), px(y));
                    let rect = |w: &mut Window, x: f32, y: f32, dx: f32, dy: f32, c: u32| {
                        if dx > 0. && dy > 0. {
                            w.paint_quad(fill(
                                Bounds::new(xy(x, y), size(px(dx), px(dy))),
                                rgba(c),
                            ));
                        }
                    };
                    let x = |t: i64| src.scale.x(t) + src.scale.left - f32::from(b.origin.x);
                    let a = x(src.start);
                    let z = x(src.end());
                    let sh = &src.shape;
                    let hovered = b.contains(&w.mouse_position());
                    let pixel = 1. / w.scale_factor();
                    if !src.fader && !selected && width > 2. * pixel {
                        rect(w, z - pixel, 0., pixel, h, 0x1010107a);
                    }
                    if selected {
                        rect(w, 0., 0., width, 0.5, 0x9a2c2cff);
                        rect(w, 0., h - 0.5, width, 0.5, 0x9a2c2cff);
                        for edge in [a, z - pixel] {
                            rect(w, edge, 0., pixel, h, 0x9a2c2cc0);
                        }
                    }
                    if let Some(gaps) = &gaps {
                        for &(lo, hi) in gaps.iter() {
                            let l = x(src.start + lo).max(0.);
                            let r = x(src.start + hi).min(width);
                            if r > l {
                                rect(w, l, 0., (r - l).max(0.5), h, 0xfaa03d76);
                                rect(w, l, 0., 0.5, h, 0xffcb70bd);
                                rect(w, r - 0.5, 0., 0.5, h, 0xffcb70bd);
                            }
                        }
                    }
                    // Source positions survive trimming, slip, copies and drag previews.
                    // Paint one warning per physical column, including with raw waves.
                    let mut last = None;
                    for at in src.marks.frames(src.offset, src.len, src.start) {
                        let sx = x(at);
                        if sx < -4. || sx > width + 4. {
                            continue;
                        }
                        let column = (sx / pixel).round() as i32;
                        if last == Some(column) {
                            continue;
                        }
                        last = Some(column);
                        rect(w, sx, HEADER, pixel, h - HEADER, 0xff694fc9);
                        for i in 0..5 {
                            rect(
                                w,
                                sx - (4 - i) as f32,
                                HEADER + i as f32,
                                (9 - 2 * i) as f32,
                                1.,
                                0xff8a59ff,
                            );
                        }
                    }
                    if let Some(mark) = sh.sync
                        && (src.start..src.end()).contains(&mark)
                    {
                        let sx = x(mark);
                        rect(w, sx, HEADER, 1., h - HEADER, 0x82e0dfe0);
                        for i in 0..5 {
                            rect(
                                w,
                                sx - i as f32,
                                h - 5. + i as f32,
                                (2 * i + 1) as f32,
                                1.,
                                0x99f5eaff,
                            );
                        }
                    }
                    if let Some((from, to)) = range {
                        let (l, r) = (x(from), x(to));
                        rect(w, l, HEADER, r - l, h - HEADER, 0x6bbbf44a);
                        for edge in [l, r] {
                            rect(w, edge, HEADER, 1., h - HEADER, 0x85d7ffff);
                        }
                    }
                    let mut draw = |curve: &clips::Curve, start: i64, fade: bool, color: u32| {
                        // Include true breakpoints as well as interpolated pixels.
                        // A vertical pair can occupy less than one pixel.
                        let lo = x(start).max(0.);
                        let hi = x(start + if fade { curve.len() } else { src.len }).min(width);
                        if hi < lo || curve.points.is_empty() {
                            return;
                        }
                        // Native XFadeCurve uses a subdued inverse alongside the
                        // primary curve. Keep our interpolation sample-accurate.
                        let inverse = fade && color != AMBER;
                        let mut path = PathBuilder::stroke(px(if inverse {
                            0.5 * pixel
                        } else if fade {
                            pixel
                        } else {
                            1.55
                        }));
                        let mut shade = fade.then(PathBuilder::fill);
                        let local = |v: f32| {
                            // Subtract session times as integers before projection.
                            // The origin may be hours away at sample zoom.
                            ((src.scale.start - start) as f64
                                + f64::from(v + f32::from(b.origin.x) - src.scale.left)
                                    * src.scale.span as f64
                                    / src.scale.width as f64)
                                .clamp(0., curve.len() as f64)
                        };
                        let value = |f: f64| {
                            let t = f.floor() as i64;
                            let g = curve.at(t);
                            if f.fract() == 0. || src.scale.span as f32 > src.scale.width {
                                return g;
                            }
                            g + (curve.at(t + 1) - g) * f.fract()
                        };
                        let y = |g: f64| {
                            if fade {
                                h - (h - pixel) * g.clamp(0., 1.) as f32
                            } else {
                                point_y(g, h)
                            }
                        };
                        let mut n = if curve.knots.is_empty() {
                            curve.points.partition_point(|p| (p.0 as f64) < local(lo))
                        } else {
                            curve.knots.partition_point(|&t| t < local(lo))
                        };
                        let first = xy(lo, y(value(local(lo))));
                        path.move_to(first);
                        if let Some(p) = &mut shade {
                            p.move_to(xy(lo, 0.));
                            p.line_to(first);
                        }
                        for i in 1..=((hi - lo).ceil() as i32).max(1) {
                            let u = (lo + i as f32).min(hi);
                            let t = local(u);
                            while n < curve.points.len() && curve.x(n) <= t {
                                let (at, v) = curve.points[n];
                                let subpixel = ((curve.x(n) - at as f64) * src.scale.width as f64
                                    / src.scale.span as f64)
                                    as f32;
                                let edge = xy(x(start + at) + subpixel, y(v));
                                path.line_to(edge);
                                if let Some(p) = &mut shade {
                                    p.line_to(edge);
                                }
                                n += 1;
                            }
                            let next = xy(u, y(value(t)));
                            path.line_to(next);
                            if let Some(p) = &mut shade {
                                p.line_to(next);
                            }
                        }
                        if let Some(mut p) = shade {
                            p.line_to(xy(hi, 0.));
                            p.close();
                            if let Ok(fill) = p.build() {
                                w.paint_path(
                                    fill,
                                    rgba(if inverse { 0xffffff0c } else { 0xd7d7d71c }),
                                );
                            }
                        }
                        if let Ok(p) = path.build() {
                            w.paint_path(
                                p,
                                if fade {
                                    rgba(if inverse { 0x00000080 } else { 0x000000ff })
                                } else {
                                    rgb(color)
                                },
                            );
                        }
                    };
                    if sh.fade_handles() && sh.in_on && src.physical_width(sh.fade_in.len()) >= 5. {
                        draw(&sh.fade_in, src.start, true, AMBER);
                    }
                    if sh.fade_handles() && sh.out_on && src.physical_width(sh.fade_out.len()) >= 5.
                    {
                        draw(&sh.fade_out, src.end() - sh.fade_out.len(), true, AMBER);
                    }
                    if sh.fade_handles() {
                        for (i, (on, curve)) in [(sh.in_on, &sh.fade_in), (sh.out_on, &sh.fade_out)]
                            .into_iter()
                            .enumerate()
                        {
                            if !on || src.physical_width(curve.len()) < 5. {
                                continue;
                            }
                            if let Some(inv) = &sh.inverse[i]
                                && inv.len() == curve.len()
                            {
                                draw(
                                    inv,
                                    if i == 0 {
                                        src.start
                                    } else {
                                        src.end() - curve.len()
                                    },
                                    true,
                                    0xa9d788,
                                );
                            }
                        }
                    }
                    let points = mode == Mode::Draw && (selected || src.fader);
                    if let Some(line) = &region_line {
                        line.paint(w, b, src.scale, src.start, src.len, points);
                        return;
                    }
                    if sh.enabled || points || src.fader {
                        draw(
                            &sh.env,
                            src.start,
                            false,
                            if !sh.enabled {
                                0x9ca9af
                            } else if src.fader {
                                0x87edb4
                            } else {
                                AQUA
                            },
                        );
                    }
                    if points {
                        for &(t, g) in &sh.env.points {
                            let u = x(src.start + t);
                            if (-4. ..=width + 4.).contains(&u) {
                                let v = point_y(g, h);
                                rect(w, u - 3.5, v - 3.5, 7., 7., 0x121c20ff);
                                rect(w, u - 2.5, v - 2.5, 5., 5., 0x80e9faff);
                            }
                        }
                    }
                    if hovered && !bypass && src.show_grips(mode, h) {
                        let d = 10. * pixel;
                        let mouse = w.mouse_position() - b.origin;
                        let origin = src.scale.left - f32::from(b.origin.x);
                        for (u, v, _) in src.grips(origin, h) {
                            let hot = (u..u + d).contains(&f32::from(mouse.x))
                                && (v..v + d).contains(&f32::from(mouse.y));
                            rect(w, u, v, d, d, 0x0b0b0bff);
                            rect(
                                w,
                                u + pixel,
                                v + pixel,
                                d - 2. * pixel,
                                d - 2. * pixel,
                                if hot { 0xe0e0e0ff } else { 0xa8a8a8ff },
                            );
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}
enum Op {
    Split,
    Duplicate,
    Erase,
    Mute,
    Invert,
    Opacity,
    Adjust(f64),
    Toggle,
    Reset,
    Nudge(i64),
}
impl Live {
    pub(super) fn edit_point(&self, s: &State) -> i64 {
        if let Some(at) = self.menu_sample {
            return at;
        }
        if !self.views.current.edit_at_head
            && let (Some(p), Some(scale)) = (self.pointer, self.last_timeline)
        {
            let bounds = self.scroll.viewport_bounds();
            let x = f32::from(p.x);
            if p.y >= bounds.top()
                && p.y < bounds.bottom()
                && (scale.left..scale.left + scale.width).contains(&x)
            {
                return self.snap_pointer(scale, p.x, false);
            }
        }
        s.snap.session.transport.sample
    }
    pub(super) fn delete_or_split(&mut self, split: bool) {
        if !split && (self.edit.curve.is_some() || (self.edit.track && self.edit.range.is_some())) {
            self.gain_splice("delete", None);
        } else if !self.edit.track && self.edit.range.is_some() {
            self.interval(if split { "split" } else { "delete" });
        } else if self.active_midi().is_some() {
            let at = self.state.as_ref().map_or(0, |s| self.edit_point(s));
            self.midi_action(
                if split {
                    midi_region::Command::Split
                } else {
                    midi_region::Command::Delete
                },
                at,
            );
        } else if self.active_clip().is_some() || self.edit.track {
            self.operate(if split { Op::Split } else { Op::Erase });
        }
    }
    pub(super) fn region_action(&mut self, j: usize) {
        if self.edit.track
            || self.active_clip().is_none()
            || !matches!(self.views.current.page, Page::Editor | Page::Split)
        {
            self.status = crate::tr("Выберите аудиообласть в редакторе").into();
            return;
        }
        match j {
            0 => self.operate(Op::Split),
            1 => self.operate(Op::Duplicate),
            2 => self.operate(Op::Mute),
            3 => self.operate(Op::Adjust(1.)),
            4 => self.operate(Op::Adjust(-1.)),
            5 | 6 => self.fade(j == 5, None),
            7 | 8 => self.crossfade(j == 7),
            9 => self.operate(Op::Erase),
            10 | 11 => self.fade(j == 10, Some(0)),
            12 => self.operate(Op::Toggle),
            19 => self.operate(Op::Invert),
            20 => self.level_targets(),
            21 => self.operate(Op::Opacity),
            _ => (),
        }
    }
    pub(super) fn active_clip(&self) -> Option<(&State, &AudioRegion, &clips::Shape)> {
        let s = self.state.as_ref()?;
        let r = s.regions.iter().find(|r| r.id == self.edit.id)?;
        Some((s, r, s.shapes.get(&r.id)?))
    }
    pub(super) fn fade_enabled(&self, input: bool) -> bool {
        self.active_clip()
            .is_some_and(|(_, _, h)| if input { h.in_on } else { h.out_on })
    }
    pub(super) fn fade_preview(&self) -> Option<Value> {
        let Some(Gesture::Clip(d)) = &self.gesture else {
            return None;
        };
        let Kind::Fade(input) = d.kind else {
            return None;
        };
        d.command.as_ref()?;
        let h = &d.preview.shape;
        let edge = if input { &h.fade_in } else { &h.fade_out };
        let inverse = h.inverse[usize::from(!input)].as_deref();
        if edge.points.len() > 64 || inverse.is_some_and(|c| c.points.len() > 64) {
            return None;
        }
        Some(json!({
            "input":input, "points":edge.points, "inverse":inverse.map(|c|&c.points),
            "knots":edge.knots, "inverse_knots":inverse.map(|c|&c.knots)
        }))
    }
    pub(super) fn set_edge(&mut self, input: bool, choice: usize) {
        if choice == 0 {
            self.crossfade(input);
            return;
        }
        if choice >= PRESETS.len() {
            if let Some((_, r, h)) = self.active_clip() {
                let n = if self.fade_enabled(input) {
                    0
                } else if input {
                    h.fade_in.len().max(64)
                } else {
                    h.fade_out.len().max(64)
                };
                self.send(Action::Clip(json!({"op":"clip.fade","region":r.id,"edge":if input{"in"}else{"out"},"length":n,"shape":"keep"})));
            }
            return;
        }
        let Some((s, r, h)) = self.active_clip() else {
            return;
        };
        let edge = if input { &h.fade_in } else { &h.fade_out };
        let width = overlap(s, &r.track_id, h, r.start, r.length)[usize::from(!input)];
        let len = if edge.len() <= 64 && width >= 64 {
            width
        } else {
            edge.len().max(64)
        };
        self.edit.preset = choice;
        self.fade(input, Some(len));
    }
    fn crossfade(&mut self, input: bool) {
        let Some((s, r, h)) = self.active_clip() else {
            return;
        };
        let n = overlap(s, &r.track_id, h, r.start, r.length)[usize::from(!input)];
        if n < 64 {
            self.status = crate::tr("На этом краю нет подходящего перекрытия нижнего слоя").into();
            return;
        }
        self.fade(input, Some(n));
    }
    fn fade(&mut self, input: bool, explicit: Option<i64>) {
        let Some((s, r, h)) = self.active_clip() else {
            return;
        };
        let here = self.edit_point(s);
        let n = if input {
            here - r.start
        } else {
            r.start + r.length - here
        };
        let len = explicit.unwrap_or(n);
        if explicit.is_none() && !(64..=r.length).contains(&len) {
            self.status = crate::tr("Поставьте курсор внутри региона для фейда").into();
            return;
        }
        if h.locked {
            return;
        }
        self.send(Action::Clip(json!({"op":"clip.fade","region":r.id,"edge":if input{"in"}else{"out"},"length":len,"shape":PRESETS[self.edit.preset].0})));
    }
    pub(super) fn nudge_objects(&mut self, delta: i64) {
        self.operate(Op::Nudge(delta));
    }
    fn operate(&mut self, op: Op) {
        if matches!(op, Op::Duplicate) && (self.edit.range.is_some() || self.ripple_active()) {
            return self.repeat_audio(1.);
        }
        if !self.edit.others.is_empty()
            || (matches!(op, Op::Duplicate)
                && self.edit.range.is_none()
                && self.active_clip().is_some())
        {
            return self.group_action(op);
        }
        if self.edit.range.is_some() && !self.edit.track {
            match op {
                Op::Split => return self.interval("split"),
                Op::Mute => return self.interval("toggle"),
                Op::Erase => return self.interval("delete"),
                _ => (),
            }
        }
        if self.edit.track {
            let Some(lane) = self
                .state
                .as_ref()
                .and_then(|s| s.shapes.lanes.get(&self.edit.id))
            else {
                return;
            };
            let track = &self.edit.id;
            let cmd = match op {
                Op::Adjust(db) if self.edit.range.is_some() => {
                    let (start, end) = self.edit.range.unwrap();
                    json!({"op":"automation.range","track":track,"start":start,"end":end,"db":db,"ramp_ms":RAMPS[self.edit.ramp]})
                }
                Op::Toggle => {
                    json!({"op":"automation.enable","track":track,"enabled":!lane.enabled})
                }
                Op::Reset => json!({"op":"automation.reset","track":track}),
                _ => return,
            };
            self.send(Action::Clip(cmd));
            return;
        }
        let Some((s, r, h)) = self.active_clip() else {
            return;
        };
        if h.locked || s.snap.session.transport.rolling {
            self.status =
                crate::tr("Для правки нужен разблокированный регион и остановленный транспорт")
                    .into();
            return;
        }
        let frame = self.edit_point(s);
        let mut cmd = match op {
            Op::Split => {
                if frame < r.start + 64 || frame > r.start + r.length - 64 {
                    self.status =
                        crate::tr("Для разреза оставьте с обеих сторон не менее 64 отсчётов")
                            .into();
                    return;
                }
                json!({"op":"clip.split","at":frame})
            }
            Op::Nudge(n) => {
                json!({"op":"clip.move","at":(r.start+n).clamp(0,(s.snap.session.end-r.length).max(0))})
            }
            Op::Duplicate => json!({"op":"clip.copy","at":r.start+r.length}),
            Op::Erase => json!({"op":"clip.delete"}),
            Op::Mute => json!({"op":"clip.mute","enabled":!r.muted}),
            Op::Invert => json!({"op":"clip.gain","gain":-r.gain}),
            Op::Opacity => json!({"op":"clip.opaque","enabled":!h.opaque}),
            Op::Toggle => json!({"op":"clip.envelope","enabled":!h.enabled}),
            Op::Reset => json!({"op":"clip.reset"}),
            Op::Adjust(db) => {
                if let Some((start, end)) = self.edit.range {
                    json!({"op":"clip.range","start":start,"end":end,"db":db,"ramp_ms":RAMPS[self.edit.ramp]})
                } else {
                    let gain = if db == 0. {
                        1.
                    } else {
                        (r.gain as f64 * 10f64.powf(db / 20.)).clamp(-16., 16.)
                    };
                    json!({"op":"clip.gain","gain":gain})
                }
            }
        };
        cmd["region"] = json!(r.id);
        self.send(Action::Clip(cmd));
    }
    pub(super) fn audio_range(&self) -> Option<(i64, i64)> {
        if self.edit.track || self.gesture.is_some() {
            return None;
        }
        let active = self.edit.range?;
        let state = self.state.as_ref()?;
        let ids = self.audio_lanes();
        let spans = self.edit.spans();
        state
            .regions
            .iter()
            .any(|r| {
                ids.contains(&r.track_id)
                    && spans
                        .iter()
                        .any(|&(a, b)| r.start < b && a < r.start + r.length)
            })
            .then_some(active)
    }
    fn ripple_active(&self) -> bool {
        match self.views.current.ripple {
            workspace::Ripple::Off => false,
            workspace::Ripple::Interview => self.audio_lanes().len() > 1,
            _ => true,
        }
    }
    pub(super) fn time_edit(&mut self, mode: &str) {
        let mut tracks = self.audio_lanes();
        let spans = self.edit.spans();
        if self.edit.track
            || self.gesture.is_some()
            || self.edit.range.is_none()
            || spans.is_empty()
            || tracks.is_empty()
        {
            self.status = crate::tr("Выделите время на аудиодорожке").into();
            return;
        }
        if mode == "insert" && spans.len() != 1 {
            self.status = crate::tr("Для вставки нужен один промежуток").into();
            return;
        }
        if self.views.current.ripple == workspace::Ripple::Audio
            && let Some(s) = self.state.as_ref()
        {
            tracks = s
                .snap
                .session
                .tracks
                .iter()
                .filter(|t| t.audio)
                .map(|t| t.id.clone())
                .collect();
        }
        self.send(Action::Clip(
            json!({"op":"clip.time","mode":mode,"tracks":tracks,"ranges":spans}),
        ));
    }
    pub(super) fn repeat_audio(&mut self, times: f64) {
        if self.gesture.is_some() || self.edit.track || self.waiting {
            return;
        }
        let mut cmd = if self.audio_range().is_some() {
            json!({"op":"clip.repeat_ranges","tracks":self.audio_lanes(),"ranges":self.edit.spans()})
        } else if let Some((tracks, regions)) = self.region_address() {
            json!({"op":"clip.repeat","tracks":tracks,"regions":regions})
        } else {
            self.status = crate::tr("Выберите аудиообласти или диапазон со звуком").into();
            return;
        };
        let ripple = match self.views.current.ripple {
            workspace::Ripple::Audio => "all_audio",
            workspace::Ripple::Interview
                if cmd["tracks"].as_array().is_none_or(|t| t.len() < 2) =>
            {
                "off"
            }
            workspace::Ripple::Off => "off",
            _ => "selected",
        };
        cmd["times"] = json!(times);
        cmd["ripple"] = json!(ripple);
        self.send(Action::Clip(cmd));
        if self.waiting && (times == 1. || self.edit.range.is_none()) {
            self.pending_repeat = Some((self.selected.clone(), self.edit.clone()));
        }
    }
    pub(super) fn accept_repeat(&mut self, previous: (String, Editor), state: &State) {
        let Some(old) = self.state.as_ref() else {
            return;
        };
        if previous.0 != self.selected
            || previous.1 != self.edit
            || self.gesture.is_some()
            || old.snap.version.revision == state.snap.version.revision
        {
            return;
        }
        if let Some((a, _)) = self.edit.range {
            let mut spans = self.edit.spans();
            let step = spans.last().unwrap().1 - spans[0].0;
            for (s, e) in &mut spans {
                *s += step;
                *e += step;
            }
            self.edit
                .set_intervals(self.marked_lanes(), spans, a + step);
        } else {
            let ids: HashSet<_> = old.regions.iter().map(|r| &r.id).collect();
            let mut fresh: Vec<_> = state
                .regions
                .iter()
                .filter(|r| !ids.contains(&r.id))
                .collect();
            if fresh.is_empty() {
                return;
            }
            fresh.sort_by_key(|r| (r.start, r.track_id == self.selected));
            if fresh.len() > 256 {
                fresh.drain(..fresh.len() - 1);
            }
            self.selected = fresh.last().unwrap().track_id.clone();
            self.edit
                .focus_objects(fresh.into_iter().map(|r| r.id.clone()).collect());
        }
        self.selection_checkpoint(previous);
    }
    pub(super) fn range_fade(&mut self) {
        if self.audio_range().is_none() {
            self.status = crate::tr("Выделите диапазон с краями аудиообластей").into();
            return;
        }
        self.send(Action::Clip(
            json!({"op":"clip.fade_range","tracks":self.audio_lanes(),"ranges":self.edit.spans()}),
        ));
    }
    pub(super) fn resize_edges(&mut self, input: bool) {
        let Some((tracks, regions)) = self.region_address() else {
            self.status = crate::tr("Выберите одну или несколько аудиообластей").into();
            return;
        };
        let Some((s, r, _)) = self.active_clip() else {
            return;
        };
        let here = self.edit_point(s);
        if !(r.start..r.start + r.length).contains(&here) {
            self.status = crate::tr("Точка правки должна быть внутри активной области").into();
            return;
        }
        // Ardour measures the trailing fade from last_sample(), inclusive.
        let length = if input {
            here - r.start
        } else {
            r.start + r.length - 1 - here
        };
        if length < 64 {
            self.status = crate::tr("Минимальная длина фейда — 64 отсчёта").into();
            return;
        }
        self.send(Action::Clip(json!({"op":"clip.fades","tracks":tracks,"regions":regions,"edge":if input {"in"}else{"out"},"length":length})));
    }
    pub(super) fn interval(&mut self, mode: &str) {
        if matches!(mode, "delete" | "cut") && self.ripple_active() {
            return self.time_edit(mode);
        }
        if self.audio_range().is_none() {
            self.status = crate::tr("В выделении нет аудио").into();
            return;
        }
        let tracks = self.audio_lanes();
        let spans = self.edit.spans();
        let mode = if mode == "toggle" {
            if self.state.as_ref().is_some_and(|s| {
                s.regions.iter().any(|r| {
                    !r.muted
                        && tracks.contains(&r.track_id)
                        && spans
                            .iter()
                            .any(|&(a, b)| r.start < b && a < r.start + r.length)
                })
            }) {
                "mute"
            } else {
                "unmute"
            }
        } else {
            mode
        };
        self.send(Action::Clip(
            json!({"op":"clip.selection","tracks":tracks,"ranges":spans,"mode":mode}),
        ));
    }
    pub(super) fn splice_selection(&mut self, mode: &str) {
        let Some((a, b)) = self.edit.range else {
            return;
        };
        if self.edit.track {
            self.gain_splice(mode, Some(a));
            return;
        }
        let Some((_, r, _)) = self.active_clip() else {
            return;
        };
        if a < r.start || b > r.start + r.length {
            return;
        }
        let last = if mode == "paste" {
            a
        } else {
            b.min(r.start + r.length - 1)
        };
        self.send(Action::Clip(
            json!({"op":"clip.splice","mode":mode,"region":r.id,
            "start":a-r.start,"end":last-r.start,"delta":0}),
        ));
    }
    fn gain_splice(&mut self, mode: &str, at: Option<i64>) -> bool {
        if self.curve_command(mode, at) {
            return true;
        }
        if !self.edit.track || self.gesture.is_some() {
            return false;
        }
        let Some(s) = self.state.as_ref() else {
            return true;
        };
        let (a, b) = if mode == "paste" {
            let t = at
                .unwrap_or_else(|| self.edit_point(s))
                .clamp(0, s.snap.session.end);
            (t, t)
        } else if let Some(span) = self.edit.range {
            span
        } else {
            self.status = crate::tr("Выберите участок фейдера инструментом R").into();
            return true;
        };
        self.send(Action::Clip(json!({"op":"automation.splice","track":self.edit.id,"start":a,"end":b,"mode":mode,"delta":0})));
        true
    }
    pub(super) fn copy_audio(&mut self, cut: bool) {
        if self.gain_splice(if cut { "cut" } else { "copy" }, None) {
            return;
        }
        if self.gesture.is_some()
            || self.edit.track
            || !matches!(self.views.current.page, Page::Editor | Page::Split)
        {
            self.status = crate::tr("Выберите аудио в редакторе").into();
            return;
        }
        if !self.edit.others.is_empty() {
            return self.group_stash(cut);
        }
        let edit = if self.audio_range().is_some()
            || (cut && self.ripple_active() && self.edit.range.is_some())
        {
            return self.interval(if cut { "cut" } else { "copy" });
        } else if self.edit.range.is_none() && self.active_clip().is_some() {
            json!({"op":"clip.stash","region":self.edit.id,"cut":cut})
        } else {
            self.status = crate::tr("Выделите область или диапазон со звуком").into();
            return;
        };
        self.send(Action::Clip(edit))
    }
    pub(super) fn paste_audio(&mut self, at: Option<i64>) {
        if self.gain_splice("paste", at) {
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let ripple = self.ripple_active();
        let at = at.unwrap_or_else(|| {
            if ripple {
                self.edit_point(s)
            } else {
                s.snap.session.transport.sample
            }
        });
        let mut dests = self.audio_lanes();
        if dests.len() <= 1 {
            dests = self
                .audio_ids()
                .into_iter()
                .skip_while(|id| id != &self.selected)
                .take(256)
                .collect();
        }
        if self.edit.track || self.gesture.is_some() || dests.is_empty() {
            self.status = crate::tr("Для вставки выберите аудиодорожку").into();
            return;
        }
        self.send(Action::Clip(if ripple {
            json!({"op":"clip.ripple_paste","tracks":dests,"at":at,"all_audio":self.views.current.ripple==workspace::Ripple::Audio})
        } else {
            json!({"op":"clip.paste_group","tracks":dests,"at":at})
        }));
    }
    pub(super) fn trim_selected(&mut self, edge: usize) {
        let Some(s) = self.state.as_ref() else { return };
        let at = self.edit_point(s);
        let Some((tracks, regions)) = self.region_address() else {
            self.status = crate::tr("Выберите аудиообласти для подрезки").into();
            return;
        };
        if self.ripple_active() {
            self.status =
                crate::tr("Для подрезки без сдвига соседей выберите режим «Слайд»").into();
            return;
        }
        let edge = ["front", "back", "previous", "next"][edge];
        self.send(Action::Clip(
            json!({"op":"clip.trim_edges","tracks":tracks,"regions":regions,"edge":edge,"at":at}),
        ))
    }
    pub(super) fn clip_key(&mut self, k: &Keystroke) -> bool {
        if matches!(self.views.current.page, Page::Editor | Page::Split)
            && self.gesture.is_none()
            && self.menu.is_none()
            && !self.edit.track
            && !k.modifiers.shift
            && !k.modifiers.alt
        {
            let main = k.modifiers.control || k.modifiers.platform;
            match k.key.as_str() {
                "j" | "о" => {
                    self.trim_selected(if main { 2 } else { 0 });
                    return true;
                }
                "k" | "л" => {
                    self.trim_selected(if main { 3 } else { 1 });
                    return true;
                }
                "h" | "р" if !main => {
                    self.transport_action("once");
                    return true;
                }
                _ => (),
            }
        }
        if k.modifiers.alt
            && !k.modifiers.shift
            && !k.modifiers.control
            && !k.modifiers.platform
            && matches!(k.key.as_str(), "f" | "а")
            && matches!(self.views.current.page, Page::Editor | Page::Split)
            && self.gesture.is_none()
            && self.menu.is_none()
            && !self.edit.track
        {
            self.open_onsets();
            return true;
        }
        if k.modifiers.alt
            && !k.modifiers.control
            && !k.modifiers.platform
            && k.modifiers.shift
            && matches!(k.key.as_str(), "x" | "ч")
            && matches!(self.views.current.page, Page::Editor | Page::Split)
            && self.gesture.is_none()
            && self.menu.is_none()
            && !self.edit.track
        {
            self.open_silence();
            return true;
        }
        if k.modifiers.alt
            && !k.modifiers.control
            && !k.modifiers.platform
            && !k.modifiers.shift
            && matches!(k.key.as_str(), "d" | "в")
            && matches!(self.views.current.page, Page::Editor | Page::Split)
            && self.gesture.is_none()
            && self.menu.is_none()
            && !self.edit.track
        {
            self.repeat_dialog();
            return true;
        }
        if matches!(self.views.current.page, Page::Editor | Page::Split)
            && self.gesture.is_none()
            && self.active_clip().is_some()
            && self.menu.is_none()
        {
            if !k.modifiers.shift
                && !k.modifiers.control
                && !k.modifiers.platform
                && matches!(k.key.as_str(), "v" | "м")
                && !self.edit.track
            {
                if let Some((s, r, _)) = self.active_clip() {
                    let at = self.edit_point(s);
                    self.send(Action::Clip(if k.modifiers.alt {
                        json!({"op":"clip.clear_sync","region":r.id})
                    } else {
                        json!({"op":"clip.sync","region":r.id,"at":at})
                    }));
                }
                return true;
            }
            if k.modifiers.alt
                && !k.modifiers.control
                && !k.modifiers.platform
                && !k.modifiers.shift
                && !self.edit.track
            {
                match k.key.as_str() {
                    "0" => self.operate(Op::Opacity),
                    "1" => self.operate(Op::Mute),
                    "3" => self.level_targets(),
                    "4" => self.reverse_regions(),
                    "8" => self.open_timefx(true, None),
                    "6" => self.operate(Op::Adjust(1.)),
                    "7" => self.operate(Op::Adjust(-1.)),
                    "9" => {
                        self.menu_at = point(px(340.), px(190.));
                        self.rename_region();
                    }
                    _ => return false,
                }
                return true;
            }
        }
        if !matches!(self.views.current.page, Page::Editor | Page::Split)
            || self.menu.is_some()
            || k.modifiers.alt
        {
            return false;
        }
        let key = k.key.as_str();
        if k.modifiers.control || k.modifiers.platform {
            if matches!(key, "g" | "п") && self.gesture.is_none() && !self.edit.track {
                self.link_regions(!k.modifiers.shift);
                return true;
            }
            if k.modifiers.shift
                || self.gesture.is_some()
                || (self.edit.track && !matches!(key, "c" | "с" | "x" | "ч" | "v" | "м"))
            {
                return false;
            }
            match key {
                "/" | "slash" => self.resize_edges(true),
                "\\" | "backslash" => self.resize_edges(false),
                "d" | "в" => self.operate(Op::Duplicate),
                "a" | "ф" => self.collect_objects(true, false),
                "u" | "г" => self.collect_objects(false, true),
                "c" | "с" => self.copy_audio(false),
                "x" | "ч" => self.copy_audio(true),
                "v" | "м" => self.paste_audio(None),
                _ => return false,
            }
            return true;
        }
        match key {
            "/" | "slash" if !k.modifiers.shift && self.gesture.is_none() => self.range_fade(),
            "escape" => {
                if self.gesture.is_some() {
                    self.cancel_drag();
                } else {
                    let before = (self.selected.clone(), self.edit.clone());
                    if self.edit.range.is_none() {
                        self.edit.clear();
                        self.edit.mode(Mode::Object);
                    } else {
                        self.edit.clear_times();
                    }
                    self.selection_checkpoint(before);
                }
                return true;
            }
            "u" | "г" if self.edit.range.is_some() => self.collect_objects(false, false),
            "a" | "ф" => self.toggle_lane(),
            "3" => self.edit.toggle_smart(),
            "c" | "с" => self.edit.mode(Mode::Cut),
            "t" | "е" => self.edit.mode(Mode::Stretch),
            "g" | "п" if !self.views.current.lab_keys => self.edit.mode(Mode::Object),
            "d" | "в" if !self.views.current.lab_keys => self.switch_mode(Mode::Draw),
            "y" | "н" => self.edit.mode(Mode::Smart),
            "o" | "щ" => self.edit.mode(Mode::Object),
            "r" | "к" => self.edit.mode(Mode::Range),
            "g" | "п" => self.switch_mode(Mode::Draw),
            "s" | "ы" if !self.edit.track && self.edit.range.is_some() => {
                self.delete_or_split(true)
            }
            "m" | "ь" if !self.edit.track && self.edit.range.is_some() => self.interval("toggle"),
            "delete" | "backspace" if self.edit.curve.is_some() || self.edit.range.is_some() => {
                self.delete_or_split(false)
            }
            _ if (!self.edit.track && self.active_clip().is_none()) || self.gesture.is_some() => {
                return false;
            }
            "s" | "ы" => self.delete_or_split(true),
            "m" | "ь" => self.operate(Op::Mute),
            "d" | "в" => self.operate(Op::Duplicate),
            "delete" | "backspace" => self.delete_or_split(false),
            "i" | "ш" if k.modifiers.shift => self.crossfade(true),
            "u" | "г" if k.modifiers.shift => self.crossfade(false),
            "i" | "ш" => self.fade(true, None),
            "u" | "г" => self.fade(false, None),
            "bracketleft" | "[" | "х" => self.operate(Op::Adjust(-1.)),
            "bracketright" | "]" | "ъ" => self.operate(Op::Adjust(1.)),
            "," | "comma" | "б" => self.operate(Op::Nudge(-1)),
            "." | "period" | "ю" => self.operate(Op::Nudge(1)),
            _ => return false,
        }
        true
    }
    pub(super) fn clip_modes(&self, cx: &Context<Self>, full: bool) -> Div {
        let lab = self.views.current.lab_keys;
        let mut bar = pack().gap(px(1.)).child(tool(
            cx,
            "smart",
            if full {
                crate::tr("Универс.")
            } else {
                "3"
            },
            self.edit.mode == Mode::Smart,
            |v, _, _| {
                v.edit.mode(if v.edit.mode == Mode::Smart {
                    Mode::Object
                } else {
                    Mode::Smart
                })
            },
        ));
        for (m, id, icon, hint) in [
            (
                Mode::Object,
                "objects",
                Icon::Grab,
                if lab {
                    crate::tr("Объекты  O")
                } else {
                    crate::tr("Объекты  G")
                },
            ),
            (
                Mode::Range,
                "range",
                Icon::Range,
                crate::tr("Выделение времени  R"),
            ),
            (
                Mode::Cut,
                "cut",
                Icon::Cut,
                crate::tr("Разрезать область  C"),
            ),
            (
                Mode::Stretch,
                "stretch",
                Icon::Stretch,
                crate::tr("Растяжение  T"),
            ),
            (
                Mode::Draw,
                "points",
                Icon::Draw,
                if lab {
                    crate::tr("Огибающая  G")
                } else {
                    crate::tr("Огибающая  D")
                },
            ),
        ] {
            bar = bar.child(icon_btn(
                cx,
                id,
                icon,
                hint,
                self.edit.mode == m || (m == Mode::Object && self.edit.mode == Mode::Smart),
                move |v| v.switch_mode(m),
            ));
        }
        bar.child(icon_btn(
            cx,
            "track-auto",
            Icon::Content,
            crate::tr("Автоматизация фейдера  A"),
            self.edit.track,
            Live::toggle_lane,
        ))
    }
    pub(super) fn clip_bar(&self, cx: &Context<Self>, width: f32) -> Div {
        if let Some((a, b)) = self.edit.lane_range() {
            let rate = self.state.as_ref().map_or(48000, |s| s.model.rate).max(1);
            let mut bar = pack()
                .px_1()
                .h(px(28.))
                .flex_none()
                .bg(rgb(0x303030))
                .overflow_hidden()
                .child(label(
                    crate::i18n::message(
                        "Диапазон    {a} … {b}    {:.3} с  ",
                        &[
                            format_args!("{a}"),
                            format_args!("{b}"),
                            format_args!("{:.3}", (b - a) as f64 / f64::from(rate)),
                        ],
                    ),
                    GOLD,
                ))
                .child(tool(
                    cx,
                    "range-head",
                    crate::tr("В начало"),
                    false,
                    move |v, _, _| v.send(Action::Seek(a)),
                ))
                .child(tool(
                    cx,
                    "range-name",
                    crate::tr("Метка…"),
                    false,
                    move |v, _, _| v.begin_add(a, true, point(px(336.), px(205.))),
                ));
            if self.audio_range().is_some() {
                bar = bar.child(label(
                    crate::i18n::message(
                        " {} дор. × {} инт. ",
                        &[
                            format_args!("{}", self.audio_lanes().len()),
                            format_args!("{}", self.edit.spans().len()),
                        ],
                    ),
                    MUTED,
                ));
                for (id, title, action) in [
                    ("range-cut", crate::tr("Разрез  S"), "split"),
                    ("range-mute", crate::tr("М  Звук"), "toggle"),
                    ("range-erase", crate::tr("Очистить  Del"), "delete"),
                ] {
                    bar = bar.child(tool(cx, id, title, false, move |v, _, _| {
                        v.interval(action)
                    }));
                }
            }
            return bar.child(tool(
                cx,
                "range-cancel",
                crate::tr("Снять  Esc"),
                false,
                |v, _, _| {
                    let _ = v.select_lanes("clear");
                },
            ));
        }
        if self.edit.track {
            return self.track_bar(cx);
        }
        let Some((s, r, shape)) = self.active_clip() else {
            return div();
        };
        let mut bar = pack()
            .px_1()
            .h(px(28.))
            .flex_none()
            .bg(rgb(0x303030))
            .overflow_hidden()
            .child(
                label(shape.name.clone(), GOLD)
                    .w(px(if width > 1400. { 149. } else { 88. }))
                    .truncate(),
            );
        if shape.locked {
            return bar.child(label(crate::tr("Регион защищён"), MUTED)).when(shape.position_locked, |b|b.child(tool(cx,"unlock-position",crate::tr("Снять фиксацию"),true,|v,_,_|{
                if let Some((_,r,_))=v.active_clip(){v.send(Action::Clip(json!({"op":"clip.position_lock","region":r.id,"enabled":false})));}
            })));
        }
        if s.snap.session.transport.rolling {
            return bar.child(label(crate::tr("Для правки остановите транспорт"), MUTED));
        }
        let e = &self.edit;
        let db = 20. * r.gain.abs().log10();
        bar = bar
            .child(tool(cx, "less-db", "−1", false, |v, _, _| {
                v.operate(Op::Adjust(-1.))
            }))
            .child(
                field(if e.range.is_some() {
                    "Δ dB".into()
                } else {
                    format!("{db:+.1} dB")
                })
                .w(px(62.)),
            )
            .child(tool(cx, "more-db", "+1", false, |v, _, _| {
                v.operate(Op::Adjust(1.))
            }));
        if e.range.is_none() {
            bar = bar.child(tool(cx, "restore-db", "0 dB", false, |v, _, _| {
                v.operate(Op::Adjust(0.))
            }));
        }
        bar = bar
            .child(tool(
                cx,
                "cut-region",
                crate::tr("Разрез  S"),
                false,
                |v, _, _| v.operate(Op::Split),
            ))
            .child(tool(cx, "mute-region", "M", r.muted, |v, _, _| {
                v.operate(Op::Mute)
            }))
            .when(e.range.is_none(), |bar| {
                bar.child(tool(
                    cx,
                    "copy-region",
                    crate::tr("Копия  D"),
                    false,
                    |v, _, _| v.operate(Op::Duplicate),
                ))
            })
            .when(e.range.is_some(), |bar| {
                bar.child(label(crate::tr(" Все слои "), GOLD))
            })
            .child(tool(
                cx,
                "del-region",
                crate::tr("Удалить"),
                false,
                |v, _, _| v.operate(Op::Erase),
            ));
        let help = match e.mode {
            Mode::Stretch => crate::tr(
                "Тяните левую или правую половину   ·   Щелчок — ввести длительность   ·   Esc — отменить",
            ),
            Mode::Cut => {
                crate::tr("Щелчок для разреза   ·   Alt без прилипания   ·   Esc для выхода")
            }
            Mode::Smart if e.range.is_none() => crate::tr(
                "Сверху — диапазон    ·    Снизу — перенос    ·    У края — обрезка    ·    Квадрат — фейд",
            ),
            Mode::Object => {
                let ms = |active: bool, curve: &clips::Curve| {
                    if active {
                        format!("{:.1}", curve.len() as f64 * 1000. / s.model.rate as f64)
                    } else {
                        crate::tr("выкл").into()
                    }
                };
                bar = bar
                    .child(label(crate::tr("  Фейды"), MUTED))
                    .child(tool(
                        cx,
                        "curve-shape",
                        format!("{}  ▸", crate::tr(PRESETS[e.preset].1)),
                        false,
                        |v, _, _| {
                            v.edit.preset = (v.edit.preset + 1) % PRESETS.len();
                        },
                    ))
                    .child(tool(
                        cx,
                        "fade-i",
                        crate::i18n::message(
                            "↗ I   {} мс",
                            &[format_args!("{}", ms(shape.in_on, &shape.fade_in))],
                        ),
                        false,
                        |v, _, _| v.fade(true, None),
                    ))
                    .child(tool(
                        cx,
                        "fade-u",
                        crate::i18n::message(
                            "↘ U   {} мс",
                            &[format_args!("{}", ms(shape.out_on, &shape.fade_out))],
                        ),
                        false,
                        |v, _, _| v.fade(false, None),
                    ));
                let pair = overlap(s, &r.track_id, shape, r.start, r.length);
                if pair[0] >= 64 {
                    bar = bar.child(tool(
                        cx,
                        "cross-in",
                        crate::tr("× Вход"),
                        false,
                        |v, _, _| v.crossfade(true),
                    ));
                }
                if pair[1] >= 64 {
                    bar = bar.child(tool(
                        cx,
                        "cross-out",
                        crate::tr("× Выход"),
                        false,
                        |v, _, _| v.crossfade(false),
                    ));
                }
                crate::tr(
                    "Край — обрезка    ·    Верхний квадрат — фейд    ·    Shift ↕ уровень    ·    Ctrl — копия",
                )
            }
            Mode::Range | Mode::Smart => {
                bar = bar.child(tool(
                    cx,
                    "ramp",
                    crate::i18n::message("Переход  {} мс  ▸", &[format_args!("{}", RAMPS[e.ramp])]),
                    false,
                    |v, _, _| v.edit.ramp = (v.edit.ramp + 1) % RAMPS.len(),
                ));
                if let Some((a, b)) = e.range {
                    bar = bar.child(field(format!(" {a} … {b} ")));
                    crate::tr("Тяните внутри выделения ↕    ·    Shift — новое выделение")
                } else {
                    crate::tr("Выделите фразу на волне и потяните её вверх или вниз")
                }
            }
            Mode::Draw => {
                bar = bar.child(tool(
                    cx,
                    "clear-env",
                    crate::tr("Сброс точек"),
                    false,
                    |v, _, _| v.operate(Op::Reset),
                ));
                crate::tr(
                    "Щелчок — точка    ·    Тяните для рисования    ·    Ctrl — прямая    ·    ПКМ — меню",
                )
            }
        };
        bar = bar.child(tool(
            cx,
            "env-on",
            crate::tr("Огибающая"),
            shape.enabled,
            |v, _, _| v.operate(Op::Toggle),
        ));
        let note = if let Some(Gesture::Clip(d)) = &self.gesture {
            d.note.clone()
        } else {
            help.to_owned()
        };
        bar.child(
            label(format!("   {note}"), MUTED)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(tool(cx, "clear-clip", "×", false, |v, _, _| {
            v.edit.clear()
        }))
    }
}
impl Live {
    pub(super) fn show_gain_for_selected(&mut self) {
        self.edit.track = true;
        self.edit.select(&self.selected);
        self.edit.mode(Mode::Range);
    }
    pub(super) fn toggle_lane(&mut self) {
        if self.edit.track {
            self.edit.mode(Mode::Object);
            return;
        }
        if self
            .state
            .as_ref()
            .is_some_and(|s| s.shapes.lanes.contains_key(&self.selected))
        {
            self.show_gain_for_selected();
        } else {
            self.status = crate::tr("Выберите аудиодорожку для автоматизации фейдера").into();
        }
    }
    pub(super) fn gain_overlay(
        &self,
        track: &str,
        s: &State,
        scale: Scale,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !self.edit.track || self.edit.id != track {
            return None;
        }
        let lane = s.shapes.lanes.get(track)?;
        let strip = s.music.console.iter().find(|r| r.id == track)?;
        let length = s.snap.session.end.max(1);
        let mut env = lane.curve.clone();
        if env.points.is_empty() {
            Arc::make_mut(&mut env).points = vec![(0, strip.gain), (length, strip.gain)];
        }
        let src = if let Some(Gesture::Clip(d)) = &self.gesture
            && d.src.fader
            && d.src.id == track
        {
            d.preview.clone()
        } else {
            Target {
                peers: None,
                copy: false,
                fader: true,
                rate: s.model.rate,
                clock: s.model.clock,
                id: track.into(),
                track: track.into(),
                start: 0,
                len: length,
                offset: 0,
                gain: 1.,
                scale,
                marks: Default::default(),
                shape: Arc::new(clips::Shape {
                    rgroup: 0,
                    inverse: [None, None],
                    layer: 0,
                    opaque: true,
                    position_locked: false,
                    sync: None,
                    name: strip.name.clone(),
                    tags: String::new(),
                    effects: 0,
                    sources: vec![],
                    limit: length,
                    locked: !lane.editable,
                    fade_in: env.clone(),
                    fade_out: env.clone(),
                    env,
                    in_on: false,
                    out_on: false,
                    enabled: lane.enabled,
                    fades: false,
                    show_fades: true,
                    trim: None,
                    fader: None,
                }),
            }
        };
        let body = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .overflow_hidden()
            .bg(rgba(0x429ead0f));
        Some(src.attach(body, &self.edit, None, None, None, cx))
    }
    fn track_bar(&self, cx: &Context<Self>) -> Div {
        let Some(s) = self.state.as_ref() else {
            return div();
        };
        let Some(lane) = s.shapes.lanes.get(&self.edit.id) else {
            return div();
        };
        let name = s
            .music
            .console
            .iter()
            .find(|t| t.id == self.edit.id)
            .map_or("", |t| t.name.as_str());
        let title = self
            .fader_pass()
            .and_then(|p| {
                let fx = self.inline_slot(&p.track, p.slot.as_deref()?)?;
                let param = fx.controls.iter().find(|q| Some(q.index) == p.index)?;
                Some(format!(
                    "{}  ·  {}",
                    param.label,
                    p.display.as_deref().unwrap_or(&param.display)
                ))
            })
            .unwrap_or_else(|| {
                crate::i18n::message("Фейдер  ·  {name}  ", &[format_args!("{name}")])
            });
        let mut bar = pack()
            .px_1()
            .h(px(28.))
            .flex_none()
            .bg(rgb(0x243235))
            .overflow_hidden()
            .child(label(title, AQUA).max_w(px(174.)).truncate());
        if let Some(p) = self.fader_pass() {
            return bar
                .child(label(
                    format!(
                        "{}   {}",
                        p.mode,
                        if p.writing {
                            crate::tr("● Запись")
                        } else {
                            crate::tr("○ Ожидание")
                        }
                    ),
                    if p.writing { RED } else { INK },
                ))
                .child(tool(
                    cx,
                    "end-pass",
                    crate::tr("Завершить"),
                    true,
                    |v, _, _| v.end_fader(false),
                ))
                .child(tool(
                    cx,
                    "cancel-pass",
                    crate::tr("Отменить проход"),
                    false,
                    |v, _, _| v.end_fader(true),
                ));
        }
        if !lane.editable {
            return bar.child(label(crate::tr("Защищённая автоматизация"), MUTED));
        }
        let route = self.edit.id.clone();
        bar = bar
            .child(
                tool(
                    cx,
                    "auto-read",
                    if lane.enabled {
                        crate::tr("Чтение")
                    } else {
                        crate::tr("Вручную")
                    },
                    lane.enabled,
                    |v, _, _| v.operate(Op::Toggle),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        v.open_fader_menu(&route, e.position);
                        cx.notify()
                    }),
                ),
            )
            .child(tool(
                cx,
                "auto-clear",
                crate::tr("Сброс точек"),
                false,
                |v, _, _| v.operate(Op::Reset),
            ));
        let text = if self.edit.mode == Mode::Range {
            bar = bar
                .child(tool(cx, "auto-less", "−1 dB", false, |v, _, _| {
                    v.operate(Op::Adjust(-1.))
                }))
                .child(tool(cx, "auto-more", "+1 dB", false, |v, _, _| {
                    v.operate(Op::Adjust(1.))
                }))
                .child(tool(
                    cx,
                    "auto-ramp",
                    crate::i18n::message(
                        "Переход  {} мс  ▸",
                        &[format_args!("{}", RAMPS[self.edit.ramp])],
                    ),
                    false,
                    |v, _, _| v.edit.ramp = (v.edit.ramp + 1) % RAMPS.len(),
                ));
            if let Some((a, b)) = self.edit.range {
                bar = bar.child(field(format!(" {a} … {b} ")));
            }
            if self.views.current.lab_keys {
                crate::tr("Диапазон по всей дорожке   ·   Тяните выделение ↕    ·    G — точки")
            } else {
                crate::tr("Диапазон по всей дорожке   ·   Тяните выделение ↕    ·    D — карандаш")
            }
        } else {
            crate::tr(
                "Тяните для рисования    ·    Ctrl — прямая    ·    ПКМ — меню точки    ·    R — диапазон",
            )
        };
        let note = if let Some(Gesture::Clip(d)) = &self.gesture {
            d.note.clone()
        } else {
            text.to_string()
        };
        bar.child(
            label(format!("   {note}"), MUTED)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(tool(cx, "close-auto", "×", false, |v, _, _| {
            v.toggle_lane()
        }))
    }
}
// Match only the nearest audible lower layer at each edge, and only
// when that layer actually ends (or begins) inside the upper region.
fn overlap(s: &State, track: &str, shape: &clips::Shape, start: i64, len: i64) -> [i64; 2] {
    if shape.layer == 0 || !shape.opaque {
        return [0, 0];
    }
    let end = start + len;
    let mut best = [None, None];
    for r in s.regions.iter().filter(|r| !r.muted && r.track_id == track) {
        let Some(h) = s.shapes.get(&r.id) else {
            continue;
        };
        if h.layer >= shape.layer {
            continue;
        }
        let (a, b) = (r.start, r.start + r.length);
        for (i, (hit, n)) in [
            (a <= start && start < b, b - start),
            (a < end && b >= end, end - a),
        ]
        .into_iter()
        .enumerate()
        {
            if hit && best[i].is_none_or(|(layer, _)| h.layer > layer) {
                best[i] = Some((h.layer, n));
            }
        }
    }
    best.map(|p| p.map_or(0, |(_, n)| if n < len { n } else { 0 }))
}

#[cfg(test)]
mod grip_tests {
    use super::{Arc, Bounds, Edges, Kind, Mode, Scale, Target, clips, fades, point, px, size};

    pub(super) fn target(dpi: f32, len: i64, fade: i64) -> Target {
        let curve = |n| {
            Arc::new(clips::Curve {
                points: vec![(0, 0.), (n, 1.)],
                knots: Vec::new(),
                mode: "spline".into(),
                upper: 1.,
            })
        };
        Target {
            peers: None,
            copy: false,
            fader: false,
            rate: 48_000,
            clock: 282_240_000,
            id: "region".into(),
            track: "track".into(),
            start: 10_000,
            len,
            offset: 500,
            gain: 1.,
            marks: Default::default(),
            shape: Arc::new(clips::Shape {
                name: String::new(),
                tags: String::new(),
                rgroup: 0,
                effects: 0,
                sources: vec![],
                locked: false,
                position_locked: false,
                sync: None,
                limit: len + 1000,
                layer: 0,
                opaque: true,
                inverse: [None, None],
                fade_in: curve(fade),
                fade_out: curve(fade),
                env: curve(len),
                in_on: true,
                out_on: true,
                enabled: false,
                fades: true,
                show_fades: true,
                fader: None,
                trim: None,
            }),
            scale: Scale {
                dpi,
                start: 0,
                span: 100_000,
                width: 1000.,
                left: 50.,
            },
        }
    }

    #[test]
    fn short_regions_keep_trim_move_and_two_accessible_fades() {
        for dpi in [1., 1.25, 1.5, 2.] {
            let t = target(dpi, (2800. / dpi).round() as i64, 64);
            let right = 150. + t.len as f32 / 100.;
            for (x, input) in [(151., true), (right - 1., false)] {
                assert!(
                    matches!(t.hit(Mode::Object, x, 1., 60., false), Kind::Fade(i) if i == input)
                );
                assert!(
                    matches!(t.hit(Mode::Smart, x, 20., 60., false), Kind::Trim(i) if i == input)
                );
                assert!(matches!(
                    t.hit(Mode::Smart, x, 1., 60., true),
                    Kind::Move(true)
                ));
            }
            assert!(matches!(
                t.hit(Mode::Object, (150. + right) * 0.5, 36., 60., false),
                Kind::Move(false)
            ));
        }
        let tiny = target(2., 900, 64);
        assert!(matches!(
            tiny.hit(Mode::Object, 151., 1., 60., false),
            Kind::Trim(true)
        ));
    }

    #[test]
    fn coincident_grips_do_not_hide_the_outgoing_fade() {
        let t = target(1., 4000, 1500);
        assert!(matches!(
            t.hit(Mode::Object, 169., 4., 70., false),
            Kind::Fade(true)
        ));
        assert!(matches!(
            t.hit(Mode::Object, 171., 4., 70., false),
            Kind::Fade(false)
        ));
    }

    #[test]
    fn far_start_does_not_hide_the_right_grips_at_sample_zoom() {
        let mut t = target(2., 51_840_000_000, 64);
        t.scale.start = t.end() - 450;
        t.scale.span = 1000;
        assert!(matches!(
            t.hit(Mode::Object, 434., 3., 60., false),
            Kind::Fade(false)
        ));
        assert!(matches!(
            t.hit(Mode::Object, 498., 58., 60., false),
            Kind::AnchoredTrim(false)
        ));
    }

    #[test]
    fn playhead_leaves_grips_and_topmost_region_edges_accessible() {
        let a = target(2., 10_000, 2500);
        let mut b = a.clone();
        b.start = a.end();
        b.id = "next".into();
        let bounds = |x| Bounds::new(point(px(x), px(10.)), size(px(100.), px(60.)));
        let edges = vec![(a, bounds(150.)), (b, bounds(250.))];
        let pick = |x, y| {
            Edges::pick(&edges, point(px(x), px(y)), Mode::Object).map(|(src, _)| src.id.as_str())
        };
        assert_eq!(pick(176., 11.), Some("region"));
        assert_eq!(pick(176., 50.), None);
        assert_eq!(pick(249.5, 50.), Some("region"));
        assert_eq!(pick(250., 50.), Some("next"));
        assert_eq!(pick(149., 50.), Some("region"));
        assert_eq!(pick(148., 50.), None);
        assert_eq!(pick(250., 70.), None);
    }

    #[test]
    fn pending_grips_use_the_waveform_viewport() {
        let t = target(1., 10_000, 2500);
        let projected = t.at_scale(Scale {
            start: 10_000,
            span: 25_000,
            dpi: 2.,
            ..t.scale
        });
        assert!(matches!(
            projected.hit(Mode::Object, 152., 4., 70., false),
            Kind::Fade(true)
        ));
        assert!(matches!(
            projected.hit(Mode::Object, 348., 4., 70., false),
            Kind::Fade(false)
        ));
        assert!(matches!(
            t.hit(Mode::Object, 176., 4., 70., false),
            Kind::Fade(true)
        ));
        assert_eq!(
            projected.scale.time(px(150.)),
            t.start + t.shape.fade_in.len()
        );
        assert_eq!(
            projected.scale.time(px(350.)),
            t.end() - t.shape.fade_out.len()
        );
    }

    #[test]
    fn vertical_transfer_leaves_unsnapped_sync_at_its_sample() {
        let mut t = target(2., 10_000, 500);
        Arc::make_mut(&mut t.shape).sync = Some(10_031);
        let snap = |p: i64| ((p + 50) / 100) * 100;
        let delta = |dx| t.move_delta(dx, (t.start, t.end()), 50_000, snap);
        assert_eq!(delta(0), 0);
        // Once the pointer actually moves horizontally, snap by the sync mark.
        assert_eq!(delta(100), 69);
        assert_eq!(delta(-100), -131);
    }

    #[test]
    fn drag_stops_when_the_outermost_group_member_reaches_an_edge() {
        let t = target(1., 10_000, 64);
        let shift = |dx| t.move_delta(dx, (2_000, 29_000), 30_000, |x| x);
        assert_eq!(shift(-4_000), -2_000);
        assert_eq!(shift(4_000), 1_000);
        assert_eq!(shift(999), 999);
        assert_eq!(shift(-1), -1);
        assert_eq!(shift(0), 0);
    }

    #[test]
    fn plain_moves_share_the_rendered_shape_and_transfers_adjust_sync_once() {
        let mut t = target(1., 10_000, 64);
        let original = t.shape.clone();
        t.place(12_000, true, None);
        assert!(Arc::ptr_eq(&t.shape, &original));
        Arc::make_mut(&mut t.shape).sync = Some(12_007);
        let fader = original.env.clone();
        t.place(11_000, false, Some(fader.clone()));
        assert_eq!(t.shape.sync, Some(11_007));
        assert_eq!(t.shape.fader.as_ref().unwrap().0, 11_000);
        t.place(t.start, false, None);
        assert_eq!(t.shape.sync, Some(11_007));
        assert!(t.shape.fader.is_none());
        assert_eq!(original.sync, None);
    }

    #[test]
    fn peers_keep_layer_order_and_distinguish_copies_from_neighbours() {
        let mut focus = target(1., 10_000, 64);
        let mut top = focus.clone();
        let mut lower = focus.clone();
        lower.id = "z".into();
        top.id = "a".into();
        focus.set_peers(vec![lower, top]);
        assert_eq!(
            focus
                .in_paint_order()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["z", "a", "region"]
        );
        assert_eq!(focus.find("a").unwrap().id, "a");
        assert!(!focus.is_original("a"));
        focus.copy = true;
        assert!(focus.is_original("z"));
        assert!(focus.is_original("region"));
        assert!(!focus.is_original("neighbour"));
        assert!(focus.find("neighbour").is_none());
    }

    #[test]
    fn drag_fades_keep_the_last_sample_and_never_switch_off_for_lack_of_space() {
        let t = target(1., 1000, 100);
        assert_eq!(t.fade_length(true, t.start + 200), Some(200));
        assert_eq!(t.fade_length(false, t.end() - 200), Some(199));
        assert_eq!(t.fade_length(true, t.end()), Some(899));
        assert_eq!(t.fade_length(false, t.start), Some(899));
        assert_eq!(target(2., 128, 64).fade_length(true, 10_099), Some(64));
        let tiny = target(2., 127, 64);
        assert_eq!(tiny.fade_length(false, 10_033), None);
        assert_eq!(tiny.fade_length(true, 10_094), None);
    }

    #[test]
    fn rejected_inverse_or_preset_keeps_bypassed_fades_unchanged() {
        let mut t = target(1., 1000, 100);
        let sh = Arc::make_mut(&mut t.shape);
        sh.in_on = false;
        sh.out_on = false;
        let mut broken = (*sh.fade_in).clone();
        broken.points.clear();
        sh.inverse[0] = Some(Arc::new(broken));
        let before = sh.clone();
        fades::project(sh, true, 250, "keep", t.clock, t.rate);
        assert_eq!(*sh, before);
        fades::project(sh, false, 250, "invalid", t.clock, t.rate);
        assert_eq!(*sh, before);
    }

    #[test]
    fn short_trim_resizes_only_overlong_primary_curves_before_anchoring() {
        let t = target(2., 2000, 1000);
        let mut sh = (*t.shape).clone();
        sh.in_on = false;
        sh.inverse[0] = Some(sh.fade_in.clone());
        fades::project(&mut sh, false, 250, "linear", t.clock, t.rate);
        let exit = sh.fade_out.clone();
        fades::trim(&mut sh, 400, t.clock, t.rate);
        assert_eq!(sh.fade_in.len(), 400);
        assert!(!sh.in_on);
        assert_eq!(sh.inverse[0].as_ref().unwrap().len(), 1000);
        assert!(Arc::ptr_eq(&sh.fade_out, &exit));
        fades::project(&mut sh, true, 127, "keep", t.clock, t.rate);
        assert!(sh.in_on);
        assert_eq!(sh.fade_in.len(), 127);
        assert_eq!(sh.inverse[0].as_ref().unwrap().len(), 127);
        assert_eq!(t.shape.fade_in.len(), 1000);
        fades::project(&mut sh, true, 0, "keep", t.clock, t.rate);
        assert!(!sh.in_on);
        assert_eq!(sh.fade_in.len(), 127);
    }
}
