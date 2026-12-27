// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-05/07. Keep the widest completed projection per region/channel, even
//! while the region is outside the viewport. No images or decoder handles.
use super::*;

const LIMIT: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
type Id = (String, usize);
struct Saved {
    source: Source,
    rate: u32,
    grid: Grid,
    shape: Option<Arc<clips::Shape>>,
    data: Arc<[Column]>,
    wider: Option<(Grid, Arc<[Column]>)>,
}
impl Saved {
    fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.data)
            + self
                .wider
                .as_ref()
                .map_or(0, |(_, d)| std::mem::size_of_val(&**d))
    }
    fn matches(
        &self,
        source: &Source,
        rate: u32,
        shape: &Option<Arc<clips::Shape>>,
        grid: Grid,
    ) -> bool {
        self.rate == rate
            && self.source.file == source.file
            && self.source.channel == source.channel
            && self.source.gain == source.gain
            && self.grid.offset == grid.offset
            && self.grid.frames == grid.frames
            && self.shape == *shape
    }
}
impl Grid {
    /// Equality of sample boundaries, including phase. A whole-pixel
    /// translation is exact only when the clipped column count also agrees.
    pub(super) fn same_columns(self, g: Self) -> bool {
        self.width == g.width
            && self.span == g.span
            && self.offset == g.offset
            && self.frames == g.frames
            && self.last - self.first == g.last - g.first
            && (i128::from(self.start) - i128::from(g.start)) * self.width as i128
                == (self.first as i128 - g.first as i128) * i128::from(self.span)
    }
    fn coverage(self, dest: Self) -> u64 {
        let a = self.range();
        let b = dest.range();
        a.end.min(b.end).saturating_sub(a.start.max(b.start))
    }
}
#[derive(Default)]
pub(super) struct Overviews {
    by_id: HashMap<Id, Saved>,
    order: VecDeque<Id>,
    bytes: usize,
    pub(super) exact: u64,
    pub(super) preview: u64,
}
impl Overviews {
    pub(super) fn remember(&mut self, key: &Id, entry: &Entry) {
        let Some(Ok(data)) = entry.result() else {
            return;
        };
        if key.0.starts_with("copy:") {
            return;
        }
        let grid = entry.grid;
        // For equally wide views keep the latest phase. Keep one additional
        // overview only for a wider range of samples than the current crop.
        let wider = self
            .by_id
            .get(key)
            .filter(|s| s.matches(&entry.source, entry.rate, &entry.shape, grid))
            .and_then(|s| {
                let (g, data) = s.wider.as_ref().map_or((s.grid, &s.data), |(g, d)| (*g, d));
                (g.coverage(g) > grid.coverage(grid)).then(|| (g, data.clone()))
            });
        let next = Saved {
            source: entry.source.clone(),
            rate: entry.rate,
            shape: entry.shape.clone(),
            grid,
            data: data.clone(),
            wider,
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
            if let Some(old) = self.by_id.remove(&first) {
                self.bytes -= old.bytes();
            }
        }
    }
    pub(super) fn lookup(
        &mut self,
        key: &Id,
        source: &Source,
        rate: u32,
        shape: &Option<Arc<clips::Shape>>,
        grid: Grid,
        preview: &mut Option<(Grid, Arc<[Column]>)>,
    ) -> Option<Arc<[Column]>> {
        let saved = self.by_id.get(key)?;
        if !saved.matches(source, rate, shape, grid) {
            return None;
        }
        let alternatives = std::iter::once((saved.grid, &saved.data))
            .chain(saved.wider.iter().map(|(g, d)| (*g, d)));
        let mut best = None;
        let mut coverage = preview.as_ref().map_or(0, |(g, _)| {
            if g.offset == grid.offset {
                g.coverage(grid)
            } else {
                0
            }
        });
        for (g, data) in alternatives {
            if g.same_columns(grid) {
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
