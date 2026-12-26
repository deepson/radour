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
}

#[derive(Default)]
pub(super) struct Strip {
    visible: Vec<Tile>,
    entries: VecDeque<Entry>,
    discarded: Vec<Image>,
    previous_start: i64,
    forward: bool,
}

impl Strip {
    pub fn reset(&mut self) {
        self.discarded
            .extend(self.entries.drain(..).filter_map(|e| e.image));
        self.visible.clear();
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
        if self.entries.len() >= CACHE
            && let Some(old) = self.entries.pop_front().and_then(|e| e.image)
        {
            self.discarded.push(old);
        }
        self.entries.push_back(Entry {
            at: tile.at(),
            clip: tile.clip,
            image,
        });
    }
    fn lookup(&self, t: Tile) -> Option<&Entry> {
        // Temporary coverage during a zoom or at the loading edge of a pan.
        // Never paint a different edit or a distant frame after a seek.
        self.entries
            .iter()
            .rev()
            .filter(|e| {
                e.clip == t.clip && e.image.is_some() && e.at.abs_diff(t.at()) <= (t.b - t.a) as u64
            })
            .min_by_key(|e| e.at.abs_diff(t.at()))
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
            .filter(|t| {
                self.entries
                    .iter()
                    .any(|e| e.at == t.at() && e.image.is_some())
            })
            .count()
    }
    pub fn plan(&mut self, cuts: &[i64], start: i64, span: i64) -> Option<Tile> {
        if start != self.previous_start {
            self.forward = start > self.previous_start;
        }
        self.previous_start = start;
        let end = start.saturating_add(span);
        let mut next = None;
        self.visible.clear();
        let mut ahead = Vec::new();
        for t in grid(cuts, start, span) {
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
        for &t in self.visible.iter().chain(&ahead) {
            if let Some(i) = self
                .entries
                .iter()
                .position(|e| e.at == t.at() && e.clip == t.clip)
            {
                let item = self.entries.remove(i).unwrap();
                self.entries.push_back(item);
            } else if next.is_none() {
                next = Some(t);
            }
        }
        next
    }
}

// Bound work even for a timeline with thousands of short cuts. A tile is
// clipped at edit boundaries, never at the scrolling viewport boundary.
fn grid(cuts: &[i64], start: i64, span: i64) -> Vec<Tile> {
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
                let slots = grid(&cuts, start, 2000);
                assert!(slots.len() < CACHE);
                for t in slots {
                    assert!(t.a >= 0 && t.a < t.b && t.b <= cuts[t.clip]);
                    assert!(!cuts.iter().any(|&v| t.a < v && v < t.b));
                }
            }
        }
        let slots = grid(&[100, 160, 260, 320], 0, 400);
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
