// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-05/07. Keep the widest completed projection per region/channel, even
//! while the region is outside the viewport. No images or decoder handles.
use super::*;

const LIMIT: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
struct Saved {
    source: Source,
    rate: u32,
    grid: Grid,
    shape: Option<Arc<clips::Shape>>,
    data: Arc<[Column]>,
    recent: bool,
    alternate: Option<(Grid, Arc<[Column]>)>,
}
impl Saved {
    fn views(&self) -> impl Iterator<Item = (Grid, &Arc<[Column]>)> {
        std::iter::once((self.grid, &self.data)).chain(self.alternate.iter().map(|(g, d)| (*g, d)))
    }
    fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.data)
            + self
                .alternate
                .as_ref()
                .map_or(0, |(_, d)| std::mem::size_of_val(&**d))
    }
    fn matches_source(&self, source: &Source, rate: u32, grid: Grid) -> bool {
        self.rate == rate
            && self.source.file == source.file
            && self.source.channel == source.channel
            && self.source.gain == source.gain
            && self.grid.offset == grid.offset
            && self.grid.frames == grid.frames
    }
}
impl Grid {
    /// Equality of sample boundaries, including phase. A whole-pixel
    /// translation is exact only when the clipped column count also agrees.
    pub(super) fn same_columns(self, g: Self) -> bool {
        i128::from(self.span) * g.width as i128 == i128::from(g.span) * self.width as i128
            && self.offset == g.offset
            && self.frames == g.frames
            && self.last - self.first == g.last - g.first
            && (i128::from(self.start) - i128::from(g.start)) * self.width as i128
                == (self.first as i128 - g.first as i128) * i128::from(self.span)
    }
    pub(super) fn same_projection(self, g: Self) -> bool {
        // Trace data is indexed by sample, including the neighbours used by
        // the connecting line. Only its x coordinates depend on the zoom.
        self.same_columns(g)
            || (self.trace()
                && g.trace()
                && self.offset == g.offset
                && self.frames == g.frames
                && self.range() == g.range())
    }
    fn coverage(self, dest: Self) -> u64 {
        let a = self.range();
        let b = dest.range();
        a.end.min(b.end).saturating_sub(a.start.max(b.start))
    }
}
#[derive(Default)]
pub(super) struct Overviews {
    by_id: HashMap<LaneKey, Saved>,
    order: VecDeque<LaneKey>,
    bytes: usize,
    pub(super) exact: u64,
    pub(super) preview: u64,
}
impl Overviews {
    pub(super) fn remember(&mut self, key: &LaneKey, entry: &Entry) {
        let Some(Ok(data)) = entry.result() else {
            return;
        };
        if key.0.starts_with("copy:") {
            return;
        }
        let grid = entry.grid;
        // Keep the widest overview, or the other level of detail when the
        // whole clip fits in both. Equal-width phase changes still replace
        // each other. Both projections count against the same byte limit.
        let previous = self.by_id.get(key);
        let alternate = previous
            .filter(|s| s.matches_source(&entry.source, entry.rate, grid))
            .and_then(|s| {
                let width = grid.coverage(grid);
                s.views()
                    .filter(|(g, _)| g.trace() != grid.trace() || g.coverage(*g) > width)
                    // A tiny new crop cannot validate an older full overview.
                    .filter(|(g, _)| g.same_gain(s.shape.as_ref(), entry.shape.as_ref()))
                    .max_by_key(|(g, _)| (g.coverage(*g), g.trace() != grid.trace()))
                    .map(|(g, data)| (g, data.clone()))
            });
        let next = Saved {
            source: entry.source.clone(),
            rate: entry.rate,
            shape: entry.shape.clone(),
            grid,
            data: data.clone(),
            alternate,
            recent: previous.is_some(),
        };
        self.bytes += next.bytes();
        if let Some(old) = self.by_id.insert(key.clone(), next) {
            self.bytes -= old.bytes();
        } else {
            self.order.push_back(key.clone());
        }
        while self.bytes > LIMIT || self.order.len() > MAX_ENTRIES {
            let Some(first) = self.order.pop_front() else {
                break;
            };
            // Second chance without moving keys or scanning the queue on hits.
            if let Some(saved) = self.by_id.get_mut(&first)
                && std::mem::take(&mut saved.recent)
            {
                self.order.push_back(first);
                continue;
            }
            if let Some(old) = self.by_id.remove(&first) {
                self.bytes -= old.bytes();
            }
        }
    }
    pub(super) fn lookup(
        &mut self,
        key: &LaneKey,
        source: &Source,
        rate: u32,
        shape: &Option<Arc<clips::Shape>>,
        grid: Grid,
        preview: &mut Option<(Grid, Arc<[Column]>)>,
    ) -> Option<Arc<[Column]>> {
        let saved = self.by_id.get_mut(key)?;
        if !saved.matches_source(source, rate, grid) {
            return None;
        }
        saved.recent = true;
        let mut best = None;
        let mut coverage = preview.as_ref().map_or(0, |(g, _)| {
            if g.offset == grid.offset {
                g.coverage(grid)
            } else {
                0
            }
        });
        for (g, data) in saved.views() {
            if !g.same_gain(saved.shape.as_ref(), shape.as_ref()) {
                continue;
            }
            if g.same_projection(grid) {
                self.exact += 1;
                return Some(data.clone());
            }
            if g.coverage(grid) > coverage {
                coverage = g.coverage(grid);
                best = Some((g, data));
            }
        }
        if let Some((g, data)) = best {
            *preview = Some((g, data.clone()));
            self.preview += 1;
        }
        None
    }
}

#[::core::prelude::v1::test]
fn eviction_spares_a_recently_reused_overview() {
    let (_dir, mut j, _) = tests::file(103);
    j.grid = Grid::crop(0, 100, 3, 100, 1).unwrap();
    let data = Cache::default().project(&j).unwrap();
    let entry = Entry {
        source: j.source.clone(),
        rate: j.rate,
        shape: None,
        grid: j.grid,
        projection: Projection::Ready(Ok(data)),
        preview: None,
        last: 0,
    };
    let mut saved = Overviews::default();
    let key = |n: usize| (n.to_string(), 0);
    for i in 0..MAX_ENTRIES {
        saved.remember(&key(i), &entry);
    }
    let hit = |saved: &mut Overviews, i| {
        saved
            .lookup(&key(i), &j.source, j.rate, &None, j.grid, &mut None)
            .is_some()
    };
    assert!(hit(&mut saved, 0));
    saved.remember(&key(MAX_ENTRIES), &entry);
    assert!(hit(&mut saved, 0));
    assert!(!hit(&mut saved, 1));
    assert_eq!(saved.by_id.len(), MAX_ENTRIES);
    assert_eq!(saved.bytes, MAX_ENTRIES * std::mem::size_of::<Column>());
}
