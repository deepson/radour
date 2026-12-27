// SPDX-License-Identifier: GPL-3.0-or-later
//! Immutable viewport lookup, prepared on the control worker when the playlist
//! or its layer map changes. Never build it on a JACK callback or a paint pass.
use super::{Session, clips};
use std::collections::HashMap;
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(super) struct Index {
    model: Weak<Session>,
    shapes: Weak<clips::Map>,
    lanes: HashMap<String, Lane>,
    by_id: HashMap<String, usize>,
    // Store only references, not all events in every repeated clip.
    marked: Vec<(usize, usize)>,
}

struct Span {
    start: i64,
    end: i64,
    // Maximum end in the Fenwick interval ending at this row.
    max_end: i64,
    row: usize,
}

struct Lane {
    spans: Vec<Span>,
    layers: u32,
}

impl Lane {
    fn build(rows: impl Iterator<Item = (usize, i64, i64, u32)>) -> Self {
        let mut layers = 1;
        let mut spans: Vec<_> = rows
            .map(|(row, start, end, layer)| {
                layers = layers.max(layer.saturating_add(1));
                Span {
                    start,
                    end,
                    max_end: end,
                    row,
                }
            })
            .collect();
        spans.sort_by_key(|r| r.start);
        // Build a range maximum tree in place, in one linear pass.
        for i in 0..spans.len() {
            let parent = i | (i + 1);
            if parent < spans.len() {
                spans[parent].max_end = spans[parent].max_end.max(spans[i].max_end);
            }
        }
        Self { spans, layers }
    }

    fn candidates(&self, left: i64, right: i64) -> impl Iterator<Item = &Span> {
        let mut end = self.spans.partition_point(|s| s.start < right);
        std::iter::from_fn(move || {
            while end > 0 {
                let span = &self.spans[end - 1];
                // The block [end & (end - 1), end) ends before the viewport.
                // A long bed under the cuts only keeps its own blocks alive.
                if span.max_end <= left {
                    end &= end - 1;
                } else {
                    end -= 1;
                    return Some(span);
                }
            }
            None
        })
    }

    fn intersect(
        &self,
        left: i64,
        right: i64,
        selected: impl Iterator<Item = usize>,
    ) -> Vec<usize> {
        let mut rows: Vec<_> = self
            .candidates(left, right)
            .filter(|s| s.end > left)
            .map(|s| s.row)
            .chain(selected)
            .collect();
        // Keep playlist order for same-layer regions. Include a selected clip
        // just once even when it is dragged *into* view from outside the cut.
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

impl Index {
    pub(super) fn refresh(this: &mut Arc<Self>, model: &Arc<Session>, shapes: &Arc<clips::Map>) {
        let source = Arc::downgrade(model);
        let curves = Arc::downgrade(shapes);
        if this.model.ptr_eq(&source) && this.shapes.ptr_eq(&curves) {
            return;
        }
        let mut next = Self {
            model: source,
            shapes: curves,
            lanes: HashMap::with_capacity(model.tracks.len()),
            by_id: HashMap::with_capacity(model.regions.len()),
            marked: Vec::new(),
        };
        for (t, track) in model.tracks.iter().enumerate() {
            let lane = Lane::build(track.regions.clone().map(|row| {
                let r = &model.regions[row];
                next.by_id.insert(r.id.clone(), row);
                let a = model.start(r) as i64;
                let layer = shapes.get(&r.id).map_or(0, |h| {
                    let marks = model.capture_marks(&h.sources);
                    if !marks.visible(r.offset as i64, r.frames as i64).is_empty() {
                        next.marked.push((t, row));
                    }
                    h.layer
                });
                (row, a, a.saturating_add(r.frames as i64), layer)
            }));
            next.lanes.insert(track.id.clone(), lane);
        }
        *this = Arc::new(next);
    }

    pub(super) fn marked(&self) -> &[(usize, usize)] {
        &self.marked
    }

    pub(super) fn row(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub(super) fn visible<'a>(
        &self,
        id: &str,
        range: std::ops::Range<usize>,
        left: i64,
        right: i64,
        selected: impl Iterator<Item = &'a str>,
    ) -> (u32, Vec<usize>) {
        let lane = &self.lanes[id];
        let pinned = selected
            .filter_map(|id| self.row(id))
            .filter(|i| range.contains(i));
        (lane.layers, lane.intersect(left, right, pinned))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsorted_overlap_with_hidden_layers_and_offscreen_drag() {
        let lane = Lane::build(
            [
                (0, 100, 110, 0),
                (1, 0, 1000, 1),
                (2, 20, 90, 2),
                (3, 100, 120, 0),
                (4, 115, 121, 3),
                (5, 800, 900, 12),
            ]
            .into_iter(),
        );
        assert_eq!(lane.layers, 13);
        assert_eq!(lane.intersect(90, 100, [].into_iter()), [1]);
        assert_eq!(
            lane.intersect(100, 115, [3, 0, 5].into_iter()),
            [0, 1, 3, 5]
        );
        assert_eq!(lane.intersect(110, 115, [].into_iter()), [1, 3]);
        assert!(lane.intersect(1000, 1500, [].into_iter()).is_empty());
        assert_eq!(lane.intersect(-120, 0, [0].into_iter()), [0]);
    }

    #[test]
    fn scrolling_over_a_long_bed_skips_finished_cuts() {
        let lane = Lane::build((0..10_000).map(|row| {
            let start = row as i64 * 100;
            let end = if row == 0 { 1_000_000 } else { start + 80 };
            (row, start, end, 0)
        }));
        let mut checked = 0;
        for row in 9_000..10_000 {
            let left = row as i64 * 100;
            let right = left + 70;
            checked += lane.candidates(left, right).count();
            assert_eq!(lane.intersect(left, right, [].into_iter()), [0, row]);
            assert_eq!(
                lane.intersect(left + 80, left + 100, [row, 0].into_iter()),
                [0, row]
            );
        }
        // A prefix maximum over the same windows visited 9,500,500 ends.
        eprintln!("individual ends checked: {checked}");
        assert!(checked < 20_000);
    }

    #[test]
    fn viewport_matches_a_linear_playlist_scan() {
        let data: Vec<_> = (0..10000)
            .map(|row| {
                let start = (row * 17389 % 20003) as i64;
                (row, start, start + (row % 257 + 1) as i64, (row % 9) as u32)
            })
            .collect();
        let lane = Lane::build(data.iter().copied());
        for left in (-1000..22000).step_by(101) {
            let selected = [91, 4, 7003];
            let right = left + 631;
            let reference: Vec<_> = data
                .iter()
                .filter(|(row, a, b, _)| *a < right && *b > left || selected.contains(row))
                .map(|r| r.0)
                .collect();
            assert_eq!(lane.intersect(left, right, selected.into_iter()), reference);
        }
    }
}
