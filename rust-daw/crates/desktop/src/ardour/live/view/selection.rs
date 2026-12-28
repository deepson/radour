// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-03. Like Ardour, share a time selection across the selected lanes.
//! The focused span is kept in Editor.range so the existing single-clip
//! envelope editor and the separate track fader lane can still use it.
use super::*;
use edit::Editor;
use std::collections::VecDeque;
type Span = (i64, i64);

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Set {
    pub lanes: Vec<String>,
    // Sorted, disjoint, excluding the active range in Editor.
    other: Vec<Span>,
    // Ruler triangles select only time. Never feed an implicit track into
    // cut, delete or a gain edit when there is no track selection.
    pub timeline: Option<Span>,
}
impl Set {
    fn marked<'a>(&'a self, selected: &'a str) -> impl Iterator<Item = &'a str> {
        let lanes = if self.timeline.is_some() {
            &[][..]
        } else {
            self.lanes.as_slice()
        };
        let fallback = (self.timeline.is_none() && lanes.is_empty()).then_some(selected);
        lanes.iter().map(String::as_str).chain(fallback)
    }
    fn includes(&self, selected: &str, id: &str) -> bool {
        self.marked(selected).any(|lane| lane == id)
    }

    fn activate(&mut self, range: &mut Option<Span>, t: i64) -> bool {
        let Some(focus) = range else { return false };
        if (focus.0..focus.1).contains(&t) {
            return true;
        }
        let Some(i) = containing(&self.other, t) else {
            return false;
        };
        // A swap alone leaves the secondary intervals out of order.
        // Re-selecting the same spans then looks like an edit and drops redo.
        let next = self.other.remove(i);
        let pos = self.other.partition_point(|r| *r < *focus);
        self.other.insert(pos, std::mem::replace(focus, next));
        true
    }

    pub fn multiple(&self) -> bool {
        self.lanes.len() > 1 || !self.other.is_empty()
    }
}

pub(super) struct SpanDrag {
    first: i64,
    press: i64,
    origin: Point<Pixels>,
    moved: bool,
    pub ruler: Option<(bool, Pixels)>,
    scale: Scale,
    pub at: Point<Pixels>,
    bypass: bool,
    pub previous: Editor,
    pub previous_route: String,
    pub original: i64,
    pub original_row: ListOffset,
    anchor_lane: String,
    draw_midi: bool,
    extend: bool,
    edge: Option<Span>,
    clip: Option<(String, i64, i64)>,
}

impl SpanDrag {
    // The dispatcher drops the gesture after mouse-up. Transfer its
    // snapshot into history instead of copying every selected lane again.
    fn take_previous(&mut self) -> (String, Editor) {
        (
            std::mem::take(&mut self.previous_route),
            std::mem::take(&mut self.previous),
        )
    }
}

#[derive(Default)]
pub(super) struct History {
    back: VecDeque<(String, Editor)>,
    forward: VecDeque<(String, Editor)>,
}
impl History {
    pub fn can_undo(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.forward.is_empty()
    }
    fn record(&mut self, previous: (String, Editor), route: &str, edit: &Editor) {
        if previous.0 == route && previous.1 == *edit {
            return;
        }
        self.forward.clear();
        if self.back.len() == 64 {
            self.back.pop_front();
        }
        self.back.push_back(previous);
    }
    fn step(
        &mut self,
        redo: bool,
        route: &mut String,
        edit: &mut Editor,
        state: Option<&State>,
    ) -> Result<(), String> {
        let (src, dst) = if redo {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let (id, mut next) = src.pop_back().ok_or(crate::tr("История выделения пуста"))?;
        if let Some(s) = state {
            next.update(s);
        }
        dst.push_back((std::mem::replace(route, id), std::mem::replace(edit, next)));
        Ok(())
    }
}

fn containing(spans: &[Span], t: i64) -> Option<usize> {
    let i = spans.partition_point(|&(_, end)| end <= t);
    spans.get(i).filter(|p| p.0 <= t).map(|_| i)
}

// Half-open intervals: touching endpoints merge, a one-sample hole survives.
fn normalize(mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain_mut(|(a, b)| {
        if *a > *b {
            std::mem::swap(a, b);
        }
        *a != *b
    });
    spans.sort_unstable();
    spans.dedup_by(|next, previous| {
        if next.0 > previous.1 {
            return false;
        }
        previous.1 = previous.1.max(next.1);
        true
    });
    spans
}
fn inclusive(ids: &[String], a: &str, b: &str) -> std::ops::Range<usize> {
    let Some(i) = ids.iter().position(|k| k == a) else {
        return 0..0;
    };
    let j = ids.iter().position(|k| k == b).unwrap_or(i);
    i.min(j)..i.max(j) + 1
}
impl Editor {
    pub fn spans(&self) -> Vec<Span> {
        let Some(active) = self.range else {
            return vec![];
        };
        let other = &self.selection.other;
        let (left, right) = other.split_at(other.partition_point(|r| *r < active));
        let mut spans = Vec::with_capacity(other.len() + 1);
        spans.extend_from_slice(left);
        spans.push(active);
        spans.extend_from_slice(right);
        spans
    }
    pub fn set_intervals(&mut self, lanes: Vec<String>, spans: Vec<Span>, active: i64) {
        self.set_merged(lanes, normalize(spans), active);
    }

    fn apply_drag(&mut self, lanes: Vec<String>, spans: Vec<Span>, active: i64) -> bool {
        // Count the union, not the unmerged pointer preview at the limit.
        let spans = normalize(spans);
        if lanes.len() > 256 || spans.len() > 128 {
            return false;
        }
        self.set_merged(lanes, spans, active);
        true
    }

    fn set_merged(&mut self, lanes: Vec<String>, mut spans: Vec<Span>, active: i64) {
        self.clear();
        let i = containing(&spans, active).unwrap_or(0);
        self.range = (!spans.is_empty()).then(|| spans.remove(i));
        self.selection = Set {
            lanes,
            other: spans,
            timeline: None,
        };
    }

    // Only the time changes on a handle drag. Rebuild the union from the
    // press snapshot on every frame so that backing out of a merge restores
    // the neighbouring ranges. Reuse the current lanes and interval buffer.
    fn resize_interval(&mut self, previous: &Editor, (a, b): Span, next: Span) {
        let original = (a.min(b), a.max(b));
        let lanes = std::mem::take(&mut self.selection.lanes);
        let mut spans = std::mem::take(&mut self.selection.other);
        spans.clear();
        spans.extend(
            previous
                .selection
                .other
                .iter()
                .copied()
                .chain(previous.range)
                .filter(|&span| span != original),
        );
        spans.push(next);
        self.set_merged(lanes, normalize(spans), next.0);
    }

    // Ctrl-click subtracts a whole interval only on a lane where it is
    // actually painted. A click in a hole must not switch the active span.
    fn subtract_interval(&mut self, route: &str, lane: &str, sample: i64) {
        if !self.selection.includes(route, lane) {
            return;
        }
        let Some(active) = self.range else { return };
        let mut spans = self.spans();
        let Some(i) = containing(&spans, sample) else {
            return;
        };
        let removed = spans.remove(i);
        let focus = if removed == active {
            spans.get(i).or_else(|| spans.last()).map_or(0, |p| p.0)
        } else {
            active.0
        };
        let lanes = std::mem::take(&mut self.selection.lanes);
        self.set_merged(lanes, spans, focus);
    }
}
impl Live {
    pub(super) fn selected_lane(&self, id: &str) -> bool {
        self.edit.selection.includes(&self.selected, id)
    }
    pub(super) fn marked_lanes(&self) -> Vec<String> {
        self.edit
            .selection
            .marked(&self.selected)
            .map(str::to_owned)
            .collect()
    }
    pub(super) fn activate_interval(&mut self, t: i64) -> bool {
        self.edit.selection.activate(&mut self.edit.range, t)
    }
    pub(super) fn selection_checkpoint(&mut self, previous: (String, Editor)) {
        self.selections.record(previous, &self.selected, &self.edit);
    }
    pub(super) fn selection_step(&mut self, redo: bool) -> Result<(), String> {
        if self.gesture.is_some() {
            return Err(crate::tr("Завершите жест").into());
        }
        self.selections.step(
            redo,
            &mut self.selected,
            &mut self.edit,
            self.state.as_deref(),
        )
    }
    pub(super) fn select_lanes(&mut self, action: &str) -> Result<(), String> {
        if self.gesture.is_some() {
            return Err(crate::tr("Завершите жест").into());
        }
        let old = (self.selected.clone(), self.edit.clone());
        if action == "clear" {
            self.edit.clear()
        } else {
            if !matches!(action, "all" | "invert") {
                return Err(crate::tr("Неизвестная команда выделения").into());
            }
            let mut ids = self.lane_ids(self.state.as_ref().ok_or(crate::tr("Нет сессии"))?);
            if action == "invert" {
                let marked: HashSet<_> = self.edit.selection.marked(&self.selected).collect();
                ids.retain(|id| !marked.contains(id.as_str()));
            }
            if ids.len() > 256 {
                return Err(crate::tr("Выбрано больше 256 дорожек").into());
            }
            if let Some(first) = ids.first() {
                self.selected = first.clone();
                let ranges = if self.edit.is_automation() {
                    vec![]
                } else {
                    self.edit.spans()
                };
                self.edit
                    .set_intervals(ids, ranges, self.edit.range.map_or(0, |p| p.0));
            } else {
                self.edit.clear()
            }
        }
        self.selection_checkpoint(old);
        Ok(())
    }
    pub(super) fn select_header(&mut self, id: &str, e: &MouseDownEvent) {
        let Some(s) = self.state.as_ref() else { return };
        let old = (self.selected.clone(), self.edit.clone());
        let mut ids = self.lane_ids(s);
        let multi = e.modifiers.control || e.modifiers.platform;
        let spans = if self.edit.is_automation() {
            vec![]
        } else {
            self.edit.spans()
        };
        if e.modifiers.shift {
            ids = ids[inclusive(&ids, &self.selected, id)].to_vec();
        } else if multi {
            let marked: HashSet<_> = self.edit.selection.marked(&self.selected).collect();
            ids.retain(|lane| marked.contains(lane.as_str()) != (lane == id))
        } else {
            ids = vec![id.to_string()];
        }
        if let Some(g) = s
            .music
            .groups
            .iter()
            .find(|g| g.active && g.select && g.tracks.iter().any(|k| k == id))
        {
            let add = ids.iter().any(|k| k == id);
            ids = self
                .lane_ids(s)
                .into_iter()
                .filter(|k| {
                    if g.tracks.contains(k) {
                        add
                    } else {
                        ids.contains(k)
                    }
                })
                .collect();
        }
        if ids.is_empty() || ids.len() > 256 {
            return;
        }
        if !ids.contains(&self.selected) || !e.modifiers.shift {
            self.selected = if ids.iter().any(|s| s == id) {
                id.to_owned()
            } else {
                ids[0].clone()
            };
        }
        self.edit
            .set_intervals(ids, spans, self.edit.range.map_or(0, |p| p.0));
        self.selection_checkpoint(old);
    }
    pub(super) fn start_range(
        &mut self,
        route: &str,
        scale: Scale,
        e: &MouseDownEvent,
        opposite: Option<Span>,
        clip: Option<(String, i64, i64)>,
    ) {
        let extend = (e.modifiers.control || e.modifiers.platform) && !self.edit.is_automation();
        let first = opposite.map_or_else(
            || self.snap_pointer(scale, e.position.x, e.modifiers.alt),
            |(_, fixed)| fixed,
        );
        let draw_midi = self.edit.draws_regions()
            && !extend
            && opposite.is_none()
            && clip.is_none()
            && self.state.as_ref().is_some_and(|s| {
                s.snap
                    .session
                    .tracks
                    .iter()
                    .any(|r| !r.audio && r.id == route)
                    && !s
                        .music
                        .clips
                        .iter()
                        .any(|c| c.track == route && (c.frame..c.end_frame).contains(&first))
            });
        self.gesture = Some(Gesture::Selection(Box::new(SpanDrag {
            draw_midi,
            first,
            press: scale.time(e.position.x),
            origin: e.position,
            moved: false,
            ruler: None,
            scale,
            at: e.position,
            bypass: e.modifiers.alt,
            previous: self.edit.clone(),
            previous_route: self.selected.clone(),
            original: scale.start,
            original_row: self.scroll.logical_scroll_top(),
            anchor_lane: route.into(),
            extend,
            edge: opposite,
            clip,
        })));
        if opposite.is_none() && !extend {
            self.selected = route.into();
            self.edit.clear()
        }
    }
    pub(super) fn timeline_span(&mut self, a: i64, b: i64) -> Result<(), String> {
        if self.gesture.is_some()
            || a < 0
            || a >= b
            || self.state.as_ref().is_none_or(|s| b > s.snap.session.end)
        {
            return Err(crate::tr("Проверьте границы выделения времени").into());
        }
        let previous = (self.selected.clone(), self.edit.clone());
        self.edit.clear();
        self.edit.selection.timeline = Some((a, b));
        self.selection_checkpoint(previous);
        Ok(())
    }
    // gtk2_ardour/editor_drag.cc, SelectionMarkerDrag at 22ed8656.
    pub(super) fn ruler_span(
        &mut self,
        bounds: Span,
        start: bool,
        scale: Scale,
        e: &MouseDownEvent,
    ) {
        if self.gesture.is_some() {
            return;
        }
        let route = self.selected.clone();
        let edge = if start { bounds } else { (bounds.1, bounds.0) };
        self.start_range(&route, scale, e, Some(edge), None);
        if let Some(Gesture::Selection(d)) = &mut self.gesture {
            d.ruler = Some((start, e.position.x));
            self.edit.clear();
            self.edit.selection.timeline = Some(bounds);
        }
    }
    pub(super) fn drag_selection(&mut self, d: &mut SpanDrag, at: Point<Pixels>, finish: bool) {
        d.at = at;
        d.scale.start = self.camera.start;
        if let Some((start, x)) = d.ruler {
            let t = self.snap_pointer(d.scale, at.x, d.bypass);
            if (at.x != x || d.scale.start != d.original)
                && (if start { t < d.first } else { t > d.first })
            {
                self.edit.selection.timeline = Some((t.min(d.first), t.max(d.first)));
            }
            if finish {
                self.selection_checkpoint(d.take_previous())
            }
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        d.moved |= d.scale.time(at.x) != d.press
            || f32::from(at.x - d.origin.x).abs() >= 1.5
            || f32::from(at.y - d.origin.y).abs() >= 1.5;
        let t = if let Some((moving, _)) = d.edge {
            // SelectionDrag::setup_pointer_offset preserves the grab point,
            // including an off-grid endpoint under a wide grip.
            d.scale
                .drag_curve_sample(
                    moving,
                    d.press,
                    at.x,
                    self.views.current.timing.magnet(s, d.bypass, &self.anchors),
                )
                .clamp(0, s.snap.session.end)
        } else {
            self.snap_pointer(d.scale, at.x, d.bypass)
        };
        let unchanged = d
            .edge
            .map_or(d.extend && t == d.first, |(moving, _)| t == moving);
        if unchanged {
            if d.moved {
                if finish {
                    (self.selected, self.edit) = d.take_previous();
                } else if self.selected != d.previous_route || self.edit != d.previous {
                    self.edit.clone_from(&d.previous);
                    self.selected.clone_from(&d.previous_route);
                }
            } else if finish && d.extend {
                // Use the physical hit, not a snap point across an endpoint.
                let hit = d.edge.map_or(d.press, |(a, b)| a.min(b));
                self.edit
                    .subtract_interval(&d.previous_route, &d.anchor_lane, hit);
                self.selection_checkpoint(d.take_previous());
            }
            return;
        }
        // Like SelectionDrag::motion, keep the last valid range when a
        // dragged handle meets or crosses its fixed endpoint.
        if let Some((moving, fixed)) = d.edge
            && t.cmp(&fixed) != moving.cmp(&fixed)
        {
            if finish {
                self.selection_checkpoint(d.take_previous());
            }
            return;
        }
        let span = (d.first.min(t), d.first.max(t));
        if d.draw_midi && span.0 < span.1 {
            if finish {
                self.edit.clear();
                self.send(Action::Music(
                    json!({"op":"music.region","track":&d.anchor_lane,"start":span.0,"end":span.1}),
                ));
            } else {
                self.edit
                    .set_intervals(vec![d.anchor_lane.clone()], vec![span], span.0);
            }
            return;
        }
        if let Some(edge) = d.edge {
            self.edit.resize_interval(&d.previous, edge, span);
            self.selected.clone_from(&d.anchor_lane);
        } else if span.0 == span.1 {
            self.edit.clear();
            if let Some((id, _, _)) = &d.clip {
                self.edit.select_inside(id);
            }
            if finish {
                self.send(Action::Seek(t));
            }
        } else {
            let ids = self.lane_ids(s);
            let bounds = self.scroll.viewport_bounds();
            let y =
                at.y.clamp(bounds.top(), (bounds.bottom() - px(1.)).max(bounds.top()));
            let target = ids
                .iter()
                .enumerate()
                .find(|(i, _)| {
                    self.scroll
                        .bounds_for_item(*i)
                        .is_some_and(|b| b.top() <= y && y < b.bottom())
                })
                .map(|(_, id)| id.as_str())
                .unwrap_or_else(|| {
                    if at.y >= bounds.bottom() {
                        ids.last().map_or(d.anchor_lane.as_str(), String::as_str)
                    } else {
                        &d.anchor_lane
                    }
                });
            let block = inclusive(&ids, &d.anchor_lane, target);
            let mut tracks = ids;
            let mut spans = Vec::new();
            if d.extend {
                let marked: HashSet<_> = d.previous.selection.marked(&d.previous_route).collect();
                tracks = tracks
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, id)| {
                        (block.contains(&i) || marked.contains(id.as_str())).then_some(id)
                    })
                    .collect();
                spans = d.previous.spans();
            } else {
                tracks.truncate(block.end);
                tracks.drain(..block.start);
            }
            spans.push(span);
            if !self.edit.apply_drag(tracks, spans, span.0) {
                self.status = crate::tr("Максимум 256 дорожек и 128 интервалов").into();
                self.edit = d.previous.clone();
                self.selected = d.previous_route.clone();
                return;
            }
            self.selected.clone_from(&d.anchor_lane);
            if !self.edit.selection.multiple()
                && !d.extend
                && let Some((id, a, b)) = &d.clip
                && span.0 >= *a
                && span.1 <= *b
            {
                self.edit.select_inside(id)
            }
        }
        if finish {
            self.selection_checkpoint(d.take_previous())
        }
    }
    pub(super) fn audio_ids(&self) -> Vec<String> {
        let Some(s) = &self.state else { return vec![] };
        let audio: HashSet<_> = s
            .snap
            .session
            .tracks
            .iter()
            .filter(|t| t.audio)
            .map(|t| &t.id)
            .collect();
        self.lane_ids(s)
            .into_iter()
            .filter(|id| audio.contains(id))
            .collect()
    }
    pub(super) fn audio_lanes(&self) -> Vec<String> {
        self.audio_ids()
            .into_iter()
            .filter(|id| self.selected_lane(id))
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::{Editor, History, inclusive, normalize};
    #[test]
    fn overlapping_reversed_touching_intervals() {
        assert_eq!(
            normalize(vec![(30, 55), (1, 5), (5, 18), (14, 22), (45, 60), (2, 2)]),
            vec![(1, 22), (30, 60)]
        )
    }
    #[test]
    fn symmetric_track_selection() {
        let ids = vec!["a".to_string(), "b".into(), "c".into()];
        assert_eq!(ids[inclusive(&ids, "c", "b")], ids[1..]);
        assert_eq!(ids[inclusive(&ids, "b", "c")], ids[1..]);
    }
    #[test]
    fn retain_primary_after_merging() {
        let mut e = Editor::default();
        e.set_intervals(
            vec!["17".into()],
            vec![(100, 200), (210, 360), (350, 450)],
            358,
        );
        assert_eq!(e.range, Some((210, 450)));
        assert_eq!(e.spans(), [(100, 200), (210, 450)]);
        e.clear();
        assert_eq!(e.spans(), []);
    }

    #[test]
    fn reversed_and_touching_spans_preserve_a_one_sample_hole() {
        let spans = normalize(vec![(8, 7), (10, 8), (2, 6), (0, 2), (7, 7), (2, 1)]);
        assert_eq!(spans, [(0, 6), (7, 10)]);
        assert_eq!(normalize(vec![(0, 6), (7, 10), (7, 6)]), [(0, 10)]);
    }

    #[test]
    fn control_click_only_subtracts_the_hit_interval_on_selected_lanes() {
        let mut e = Editor::default();
        e.set_intervals(
            vec!["a".into(), "c".into()],
            vec![(1, 4), (5, 6), (9, 10), (21, 22)],
            21,
        );
        let before = e.clone();
        e.subtract_interval("a", "b", 2);
        e.subtract_interval("a", "a", 4);
        e.subtract_interval("a", "c", 6);
        assert!(e == before);
        e.subtract_interval("a", "c", 5);
        assert_eq!(e.spans(), [(1, 4), (9, 10), (21, 22)]);
        assert_eq!(e.range, Some((21, 22)));
        e.subtract_interval("a", "a", 21);
        assert_eq!(e.range, Some((9, 10)));
        assert_eq!(e.selection.lanes, ["a", "c"]);
        e.subtract_interval("a", "a", 9);
        e.subtract_interval("a", "c", 1);
        assert!(e.spans().is_empty());
        assert_eq!(e.selection.lanes, ["a", "c"]);
    }

    #[test]
    fn time_only_selection_never_supplies_a_fallback_lane() {
        let mut e = Editor::default();
        assert!(e.selection.includes("left", "left"));
        e.selection.timeline = Some((500, 501));
        assert!(!e.selection.includes("left", "left"));
    }

    #[test]
    fn drag_limit_applies_after_merging_and_rejection_is_atomic() {
        let lanes = vec!["a".to_string()];
        let mut spans: Vec<_> = (0..128).map(|i| (3 * i, 3 * i + 1)).collect();
        spans.push((382, 383));
        let mut e = Editor::default();
        assert!(e.apply_drag(lanes.clone(), spans, 382));
        assert_eq!(e.spans().len(), 128);
        assert_eq!(e.range, Some((381, 383)));
        let before = e.clone();
        let mut excess = e.spans();
        excess.push((384, 385));
        assert!(!e.apply_drag(lanes, excess, 384));
        assert!(e == before);
        assert!(!e.apply_drag((0..257).map(|i| i.to_string()).collect(), vec![(1, 2)], 1));
        assert!(e == before);
    }

    #[test]
    fn changing_focus_preserves_sorted_intervals_and_noop_keeps_redo() {
        let ids: Vec<_> = (0..256).map(|i| i.to_string()).collect();
        let intervals: Vec<_> = (0..128).map(|i| (5 * i, 5 * i + 2)).collect();
        let mut edit = Editor::default();
        edit.set_intervals(ids.clone(), intervals.clone(), 0);
        for i in 0..128 {
            let at = 5 * ((i * 73) % 128);
            assert!(edit.selection.activate(&mut edit.range, at + 1));
            assert_eq!(edit.range, Some((at, at + 2)));
            assert!(!edit.selection.activate(&mut edit.range, at + 2));
            assert_eq!(edit.spans(), intervals);
            assert!(edit.selection.other.is_sorted());
        }
        let mut history = History::default();
        let mut route = "0".to_string();
        let old = (route.clone(), edit.clone());
        edit.clear();
        history.record(old, &route, &edit);
        history.step(false, &mut route, &mut edit, None).unwrap();
        let old = (route.clone(), edit.clone());
        edit.set_intervals(ids, intervals, edit.range.unwrap().0);
        history.record(old, &route, &edit);
        assert!(history.can_redo());
        assert!(!history.can_undo());
        history.step(true, &mut route, &mut edit, None).unwrap();
        assert!(edit.spans().is_empty());
    }

    #[test]
    fn selection_history_evicts_only_the_oldest_and_branches_on_a_real_change() {
        let mut history = History::default();
        let mut route = "0".to_owned();
        let mut edit = Editor::default();
        for i in 1..=96 {
            let old = (route, edit);
            route = i.to_string();
            edit = Editor::default();
            edit.set_intervals(vec![route.clone()], vec![(i, i + 1), (200, 201)], i);
            history.record(old, &route, &edit);
        }
        for redo in [false, true] {
            for n in 1..=64 {
                history.step(redo, &mut route, &mut edit, None).unwrap();
                let i = if redo { 32 + n } else { 96 - n };
                assert_eq!(route, i.to_string());
                assert_eq!(edit.selection.lanes, [route.as_str()]);
                assert_eq!(edit.range, Some((i, i + 1)));
                assert_eq!(edit.spans(), [(i, i + 1), (200, 201)]);
                assert_eq!(history.back.len() + history.forward.len(), 64);
            }
            assert!(history.step(redo, &mut route, &mut edit, None).is_err());
        }
        history.step(false, &mut route, &mut edit, None).unwrap();
        let old = (route.clone(), edit.clone());
        edit.subtract_interval(&route, &route, 200);
        history.record(old, &route, &edit);
        assert!(!history.can_redo());
        history.step(false, &mut route, &mut edit, None).unwrap();
        assert_eq!(edit.spans(), [(95, 96), (200, 201)]);
    }

    #[test]
    fn dragging_back_out_of_a_merge_restores_every_neighbour_and_lane() {
        let lanes: Vec<_> = (0..256).map(|i| i.to_string()).collect();
        let intervals: Vec<_> = (0..128).map(|i| (5 * i, 5 * i + 2)).collect();
        let mut edit = Editor::default();
        edit.set_intervals(lanes.clone(), intervals.clone(), 500);
        let before = edit.clone();
        let original_lanes = edit.selection.lanes.as_ptr();
        let original_buffer = edit.selection.other.as_ptr();
        for end in [635, 201, 202, 205, 204, 505, 206, 203] {
            edit.resize_interval(&before, (202, 200), (200, end));
            let mut expected = intervals.clone();
            expected[40] = (200, end);
            assert_eq!(edit.spans(), normalize(expected));
            assert_eq!(edit.selection.lanes, lanes);
            assert_eq!(edit.selection.lanes.as_ptr(), original_lanes);
            assert_eq!(edit.selection.other.as_ptr(), original_buffer);
        }
        assert_eq!(edit.range, Some((200, 203)));
        assert_eq!(edit.spans()[41], (205, 207));
        assert_eq!(before.spans(), intervals);
    }
}
