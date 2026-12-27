// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-01. A pan changes the projection of the strip, never the source
//! time of an already visible tile. Keep absolute sample keys in the cache.
use gpui::{RenderImage, Window};
use std::collections::VecDeque;
use std::sync::Arc;

const VISIBLE: usize = 8;
const PREFETCH: i64 = 2;
const CACHE: usize = 96;
const LIMIT: usize = CACHE / 2;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Tile {
    pub a: i64,
    pub b: i64,
    clip: usize,
    revision: u64,
}

impl Tile {
    pub fn at(self) -> i64 {
        self.a + (self.b - self.a) / 2
    }
}

type Image = Arc<RenderImage>;
struct Entry {
    at: i64,
    clip: usize,
    image: Option<Image>,
    // Retry a failed visible decode once, after filling the other cells.
    retry: bool,
}

impl Entry {
    fn matches(&self, tile: Tile) -> bool {
        self.clip == tile.clip && self.at == tile.at()
    }
}

#[derive(Default)]
pub(super) struct Strip {
    revision: u64,
    rate: u32,
    inferred: bool,
    cuts: Vec<i64>,
    visible: Vec<Tile>,
    entries: VecDeque<Entry>,
    discarded: Vec<Image>,
    previous_start: i64,
    forward: bool,
}

impl Strip {
    pub fn reset(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.cuts.clear();
        self.discarded
            .extend(self.entries.drain(..).filter_map(|e| e.image));
        self.visible.clear();
    }
    // A linked document supplies sample-accurate cuts. Other documents
    // derive boundaries once per successful edit or sample-rate change.
    pub fn configure(&mut self, rate: u32, cuts: &[i64], infer: impl FnOnce() -> Vec<i64>) -> bool {
        let inferred = cuts.is_empty();
        if self.rate == rate
            && self.inferred == inferred
            && !self.cuts.is_empty()
            && (inferred || self.cuts == cuts)
        {
            return false;
        }
        self.reset();
        self.rate = rate;
        self.inferred = inferred;
        if inferred {
            self.cuts = infer();
        } else {
            self.cuts.extend_from_slice(cuts);
        }
        true
    }
    pub fn images(self) -> impl Iterator<Item = Image> {
        self.discarded
            .into_iter()
            .chain(self.entries.into_iter().filter_map(|e| e.image))
    }
    pub fn release(&mut self, w: &mut Window) {
        for old in self.discarded.drain(..) {
            let _ = w.drop_image(old);
        }
    }
    pub fn accept(&mut self, tile: Tile, image: Option<Image>) {
        // A seek or zoom changes demand but not the source. Only an edit
        // or a new timebase invalidates an in-flight reply.
        if tile.revision != self.revision {
            return;
        }
        if let Some(entry) = self.entries.iter_mut().find(|e| e.matches(tile)) {
            if entry.image.is_none() {
                entry.image = image;
                entry.retry = false;
            }
            return;
        }
        if self.entries.len() >= CACHE
            && let Some(old) = self.entries.pop_front().and_then(|e| e.image)
        {
            self.discarded.push(old);
        }
        self.entries.push_back(Entry {
            at: tile.at(),
            clip: tile.clip,
            retry: image.is_none(),
            image,
        });
    }
    pub fn failed_visible(&self, tile: Tile) -> bool {
        tile.revision == self.revision
            && self
                .visible
                .iter()
                .any(|t| t.clip == tile.clip && t.at() == tile.at())
            && self
                .entries
                .iter()
                .any(|e| e.matches(tile) && e.image.is_none() && !e.retry)
    }
    fn lookup(&self, t: Tile) -> Option<&Entry> {
        // Temporary coverage during a zoom or at the loading edge of a pan.
        // Never paint a different edit or a distant frame after a seek.
        let at = t.at();
        let mut best = None;
        for entry in self.entries.iter().filter(|e| e.clip == t.clip) {
            if entry.at == at && !entry.retry {
                // In particular, never leave a borrowed neighbour on screen
                // indefinitely once the decoder has exhausted its retries.
                return entry.image.is_some().then_some(entry);
            }
            let distance = entry.at.abs_diff(at);
            if entry.image.is_some()
                && distance <= (t.b - t.a) as u64
                && best.is_none_or(|(key, _)| (distance, entry.at) < key)
            {
                best = Some(((distance, entry.at), entry));
            }
        }
        best.map(|(_, entry)| entry)
    }
    pub fn frames(&self) -> impl Iterator<Item = (i64, i64, Option<&Image>)> {
        self.visible.iter().map(|&tile| {
            (
                tile.a,
                tile.b,
                self.lookup(tile).and_then(|e| e.image.as_ref()),
            )
        })
    }
    pub fn count(&self) -> usize {
        self.visible
            .iter()
            .filter(|&&t| {
                self.entries
                    .iter()
                    .any(|e| e.matches(t) && e.image.is_some())
            })
            .count()
    }
    pub fn next(&mut self, start: i64, span: i64) -> Option<Tile> {
        if start != self.previous_start {
            self.forward = start > self.previous_start;
        }
        self.previous_start = start;
        let end = start.saturating_add(span);
        self.visible.clear();
        let mut ahead = Vec::new();
        for t in grid(&self.cuts, start, span, self.revision) {
            if t.a < end && t.b > start {
                self.visible.push(t);
            } else {
                ahead.push(t);
            }
        }
        // Decode visible tiles first. Fill the nearest margin in the direction
        // of travel, then the opposite margin for immediate reverse scroll.
        ahead.sort_by_key(|t| {
            let right = t.a >= end;
            (
                if right { t.a - end } else { start - t.b },
                right != self.forward,
            )
        });
        // A failure is scoped to this visit. A seek away and back can
        // recover a decoder, while a permanently bad frame cannot spin.
        self.entries.retain(|e| {
            e.image.is_some() || self.visible.iter().chain(&ahead).any(|&t| e.matches(t))
        });
        let mut blank = None;
        let mut refine = None;
        let mut retry = None;
        let mut prefetch = None;
        for (i, &t) in self.visible.iter().chain(&ahead).enumerate() {
            let visible = i < self.visible.len();
            if let Some(index) = self.entries.iter().position(|e| e.matches(t)) {
                let item = self.entries.remove(index).unwrap();
                if item.retry && visible {
                    retry.get_or_insert(t);
                }
                self.entries.push_back(item);
            } else if !visible {
                prefetch.get_or_insert(t);
            } else if blank.is_none() {
                if self.lookup(t).is_none() {
                    blank = Some(t);
                } else {
                    refine.get_or_insert(t);
                }
            }
        }
        blank.or(refine).or(retry).or(prefetch)
    }
}

// Bound work even for a timeline with thousands of short cuts. A tile is
// clipped at edit boundaries, never at the scrolling viewport boundary.
fn grid(cuts: &[i64], start: i64, span: i64, revision: u64) -> Vec<Tile> {
    let Some(&duration) = cuts.last() else {
        return vec![];
    };
    if span <= 0 || duration <= 0 {
        return vec![];
    }
    if span >= duration && cuts.len() <= VISIBLE {
        // When the whole film fits distribute the preview budget once by
        // splitting the longest shot. Do not recalculate on viewport motion.
        let mut result: Vec<_> = cuts
            .iter()
            .enumerate()
            .map(|(i, &b)| Tile {
                a: if i == 0 { 0 } else { cuts[i - 1] },
                b,
                clip: i,
                revision,
            })
            .filter(|t| t.b > t.a)
            .collect();
        while result.len() < VISIBLE {
            let Some((i, &tile)) = result.iter().enumerate().max_by_key(|(_, t)| t.b - t.a) else {
                break;
            };
            if tile.b - tile.a < 2 {
                break;
            }
            result[i].b = tile.at();
            result.insert(
                i + 1,
                Tile {
                    a: tile.at(),
                    ..tile
                },
            );
        }
        return result;
    }
    let step = ((span - 1) / VISIBLE as i64 + 1).max(1);
    let first = start.saturating_sub(PREFETCH * step).max(0);
    let end = start
        .saturating_add(span)
        .saturating_add(PREFETCH * step)
        .min(duration);
    let mut result = Vec::with_capacity(16);
    let mut a = first / step * step;
    while a < end {
        let b = a.saturating_add(step).min(duration);
        let first_clip = cuts.partition_point(|&e| e <= a);
        let last_clip = cuts.partition_point(|&e| e < b);
        let n = last_clip - first_clip + 1;
        // Uniformly sample exceptionally dense edits instead of showing the
        // wrong clip over an unrepresented interval.
        let budget = if cuts.len() <= LIMIT { n } else { n.min(3) };
        for j in 0..budget {
            let i = first_clip
                + if budget == n {
                    j
                } else {
                    j * (n - 1) / (budget - 1)
                };
            let left = if i == 0 { a } else { a.max(cuts[i - 1]) };
            let right = b.min(cuts[i]);
            if left < right {
                result.push(Tile {
                    a: left,
                    b: right,
                    clip: i,
                    revision,
                });
            }
        }
        a = b;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    impl Strip {
        fn plan(&mut self, cuts: &[i64], start: i64, span: i64) -> Option<Tile> {
            self.configure(48000, cuts, || unreachable!());
            self.next(start, span)
        }
    }

    fn frame() -> Image {
        Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    }
    fn warm(s: &mut Strip, cuts: &[i64], start: i64, span: i64) {
        for _ in 0..CACHE {
            let Some(tile) = s.plan(cuts, start, span) else {
                return;
            };
            s.accept(tile, Some(frame()));
        }
        panic!("no convergence");
    }
    #[test]
    fn inferred_boundaries_are_cached_until_the_timebase_or_document_changes() {
        let mut s = Strip::default();
        s.configure(48000, &[], || vec![1000]);
        let old = s.next(0, 800).unwrap();
        s.configure(48000, &[], || unreachable!());
        s.configure(44100, &[], || vec![1000]);
        s.next(0, 800);
        s.accept(old, Some(frame()));
        assert_eq!(s.count(), 0);
        s.reset();
        s.configure(44100, &[], || vec![117, 1000]);
        s.next(0, 800);
        assert!(s.frames().any(|(a, _, _)| a == 117));
        s.configure(44100, &[123, 1000], || unreachable!());
        s.next(0, 800);
        assert!(s.frames().any(|(a, _, _)| a == 123));
    }

    #[test]
    fn old_reply_after_reset_is_not_a_thumbnail_of_the_new_cut() {
        let mut s = Strip::default();
        let tile = s.plan(&[4000], 0, 800).unwrap();
        s.reset();
        let current = s.plan(&[4000], 0, 800).unwrap();
        assert_eq!(current.at(), tile.at());
        s.accept(tile, Some(frame()));
        assert_eq!(s.count(), 0);
        assert!(s.frames().all(|(_, _, img)| img.is_none()));
        s.accept(current, Some(frame()));
        assert_eq!(s.count(), 1);
    }

    #[test]
    fn a_transient_error_does_not_leave_a_neighbour_in_place_forever() {
        let mut s = Strip::default();
        let tile = s.plan(&[4000], 0, 800).unwrap();
        s.accept(tile, None);
        let next = s.plan(&[4000], 0, 800).unwrap();
        assert_ne!(next.at(), tile.at());
        s.accept(next, Some(frame()));
        warm(&mut s, &[4000], 0, 800);
        assert_eq!(s.count(), VISIBLE);
        assert!(s.frames().all(|(_, _, img)| img.is_some()));
    }

    #[test]
    fn a_bad_frame_stops_retrying_until_it_leaves_the_window() {
        let mut s = Strip::default();
        let mut failures = 0;
        for _ in 0..CACHE {
            let Some(tile) = s.plan(&[10000], 0, 800) else {
                break;
            };
            if tile.a == 0 {
                failures += 1;
                s.accept(tile, None);
                assert_eq!(s.failed_visible(tile), failures == 2);
            } else {
                s.accept(tile, Some(frame()));
            }
        }
        assert_eq!(failures, 2);
        assert!(s.plan(&[10000], 0, 800).is_none());
        assert_eq!(s.count(), VISIBLE - 1);
        assert!(s.frames().next().unwrap().2.is_none());
        warm(&mut s, &[10000], 5000, 800);
        warm(&mut s, &[10000], 0, 800);
        assert_eq!(s.count(), VISIBLE);
    }

    #[test]
    fn a_late_reply_is_reusable_when_seeking_back() {
        let mut s = Strip::default();
        let cuts = [117, 2200, 10000];
        let late = s.plan(&cuts, 0, 800).unwrap();
        let img = frame();
        s.plan(&cuts, 7200, 1600);
        s.accept(late, Some(img.clone()));
        assert!(s.frames().all(|(_, _, frame)| frame.is_none()));
        s.plan(&cuts, 0, 800);
        assert_eq!(s.count(), 1);
        assert!(Arc::ptr_eq(s.frames().next().unwrap().2.unwrap(), &img));
    }

    #[test]
    fn moving_a_cut_cannot_count_or_paint_a_frame_from_the_old_grid() {
        let mut s = Strip::default();
        warm(&mut s, &[4000], 0, 800);
        s.plan(&[100, 4000], 0, 800);
        assert_eq!(s.count(), 0);
        assert!(s.frames().all(|(_, _, img)| img.is_none()));
    }

    #[test]
    fn panning_does_not_flip_an_equidistant_preview_with_lru_order() {
        let mut s = Strip::default();
        let cuts = [4000];
        s.plan(&cuts, 0, 800);
        s.accept(s.visible[0], Some(frame()));
        s.accept(s.visible[2], Some(frame()));
        let before = s.frames().nth(1).unwrap().2.unwrap().clone();
        s.plan(&cuts, 100, 800);
        let (a, _, after) = s.frames().next().unwrap();
        assert_eq!(a, 100);
        assert!(Arc::ptr_eq(&before, after.unwrap()));
    }

    #[test]
    fn fill_a_blank_before_refining_adjacent_coverage() {
        let mut s = Strip::default();
        warm(&mut s, &[4000], 0, 800);
        let next = s.plan(&[4000], 700, 800).unwrap();
        assert!(s.lookup(next).is_none());
        assert_eq!(next.a, 1100);
    }

    #[test]
    fn a_duplicate_reply_cannot_evict_or_replace_an_exact_image() {
        let mut s = Strip::default();
        let tile = s.plan(&[4000], 0, 800).unwrap();
        let first = frame();
        s.accept(tile, Some(first.clone()));
        s.accept(tile, Some(frame()));
        s.accept(tile, None);
        assert_eq!(s.entries.len(), 1);
        assert!(Arc::ptr_eq(s.frames().next().unwrap().2.unwrap(), &first));
    }

    #[test]
    fn pan_keeps_the_same_frames_including_both_margins() {
        let mut strip = Strip::default();
        let cuts = [4000];
        warm(&mut strip, &cuts, 800, 800);
        let before: Vec<_> = strip
            .frames()
            .map(|(a, _, img)| (a, img.unwrap().clone()))
            .collect();
        assert_eq!(before.len(), 8);
        for x in [801, 877, 900, 973, 1000, 799, 701, 600, 800] {
            strip.plan(&cuts, x, 800);
            for (a, b, img) in strip.frames() {
                let img = img.unwrap();
                assert_eq!(b - a, 100);
                assert_eq!(a % 100, 0);
                if let Some((_, cached)) = before.iter().find(|e| e.0 == a) {
                    assert!(Arc::ptr_eq(img, cached));
                }
            }
        }
    }
    #[test]
    fn late_reply_cannot_replace_visible_images_or_cross_an_edit() {
        let mut strip = Strip::default();
        let cuts = [117, 10000];
        let late = strip.plan(&cuts, 0, 800).unwrap();
        warm(&mut strip, &cuts, 7200, 800);
        strip.accept(late, Some(frame()));
        assert!(strip.frames().all(|(_, _, img)| img.is_some()));
        strip.plan(&cuts, 0, 800);
        assert!(
            strip
                .frames()
                .filter(|(a, _, _)| *a >= 117)
                .all(|(_, _, img)| img.is_none())
        );
        strip.reset();
        assert_eq!(strip.count(), 0);
    }
    #[test]
    fn thumbnails_stop_at_real_edits_even_when_panned() {
        for n in [1, 2, 7, 9, 20, 1100] {
            let cuts: Vec<_> = (1..=n).map(|i| i * 137).collect();
            for start in [0, 1, 100, 137, 158, 5000] {
                let slots = grid(&cuts, start, 2000, 0);
                assert!(slots.len() < CACHE);
                for t in slots {
                    assert!(t.a >= 0 && t.a < t.b && t.b <= cuts[t.clip]);
                    assert!(!cuts.iter().any(|&v| t.a < v && v < t.b));
                }
            }
        }
        let slots = grid(&[100, 160, 260, 320], 0, 400, 0);
        assert!(slots.windows(2).all(|p| p[0].b == p[1].a));
        assert_eq!(slots[7].b, 320);
    }
    #[test]
    fn zoom_and_long_scroll_keep_cache_bounded() {
        let mut strip = Strip::default();
        warm(&mut strip, &[200000], 0, 800);
        strip.plan(&[200000], 7, 700);
        assert!(strip.frames().all(|(_, _, img)| img.is_some()));
        for x in (0..100000).step_by(173) {
            warm(&mut strip, &[200000], x, 800);
            assert!(strip.entries.len() <= CACHE);
            strip.discarded.clear();
        }
    }
}
