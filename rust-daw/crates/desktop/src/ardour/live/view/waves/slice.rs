// SPDX-License-Identifier: GPL-3.0-or-later
//! Retarget an exact projection without decoding samples on the display thread.
use super::{Arc, Column, Entry, Grid, Guard, Job, Projection, Source, clips};
use std::ops::Range;

// Entry.grid and Entry.shape follow the viewport. Keep the actual job immutable
// so a second resize can grow back, and must validate the newly exposed gain.
pub(super) struct Pending {
    pub guard: Guard,
    grid: Grid,
    shape: Option<Arc<clips::Shape>>,
}
impl Pending {
    pub(super) fn new(job: &Job) -> Self {
        Self {
            guard: job.guard.clone(),
            grid: job.grid,
            shape: job.shape.clone(),
        }
    }

    pub(super) fn finish(&self, target: Grid, result: super::Result<Arc<[Column]>>) -> Projection {
        if self.grid == target || self.grid.same_projection(target) {
            return Projection::Ready(result);
        }
        // A read error outside the new view need not affect it. Retry just
        // the visible range, retaining any drawing until that reply arrives.
        match result
            .ok()
            .and_then(|data| Grid::crop_data(&data, self.grid.subset(target)?))
        {
            Some(data) => Projection::Ready(Ok(data)),
            None => Projection::Deferred,
        }
    }
}

impl Grid {
    // A reduced column cannot tell which sample made its peak. Hide only
    // bins straddling a *trim* edge until their new reductions arrive. At a
    // viewport edge retain the intersecting bin for a continuous zoom preview.
    pub(super) fn preview_columns(self, dest: Self) -> Range<usize> {
        let offset = i128::from(dest.offset) - i128::from(self.offset);
        let from = self.range();
        let to = dest.range();
        let start = i128::from(from.start).max(offset + i128::from(to.start));
        let end = i128::from(from.end).min(offset + i128::from(to.end));
        if start >= end {
            return 0..0;
        }
        if self.trace() {
            let at = |frame| (frame - i128::from(from.start)) as usize;
            return at(start)..at(end);
        }
        let pixel = |frame| {
            ((frame + i128::from(self.start)) * self.width as i128 / i128::from(self.span)) as usize
        };
        let mut first = pixel(start);
        let mut last = pixel(end - 1) + 1;
        if i128::from(self.boundary(first)) < offset {
            first += 1;
        }
        if i128::from(self.boundary(last)) > offset + i128::from(dest.frames) {
            last -= 1;
        }
        first.min(last) - self.first..last - self.first
    }

    fn subset(self, dest: Self) -> Option<Range<usize>> {
        if self.trace() != dest.trace() {
            return None;
        }
        let offset = i128::from(dest.offset) - i128::from(self.offset);
        if self.trace() {
            // Trace data includes the neighbours that draw the edge segments.
            let from = self.range();
            let to = dest.range();
            let delta = offset - i128::from(from.start);
            let start = usize::try_from(i128::from(to.start) + delta).ok()?;
            let end = usize::try_from(i128::from(to.end) + delta).ok()?;
            return (end <= (from.end - from.start) as usize).then_some(start..end);
        }
        // The two lattices must have equal pitch and differ by an integral
        // number of columns. Keep this integer even far beyond f64 precision.
        let span = i128::from(self.span);
        if span * dest.width as i128 != i128::from(dest.span) * self.width as i128 {
            return None;
        }
        let shift = (offset + i128::from(self.start) - i128::from(dest.start)) * self.width as i128;
        if shift % span != 0 {
            return None;
        }
        let first = usize::try_from(dest.first as i128 + shift / span).ok()?;
        let last = first.checked_add(dest.last - dest.first)?;
        // Trimming can change the first or last reduction even when the
        // columns still line up on screen. Check both clipped sample edges.
        if first < self.first
            || last > self.last
            || i128::from(self.boundary(first)) != offset + i128::from(dest.boundary(dest.first))
            || i128::from(self.boundary(last)) != offset + i128::from(dest.boundary(dest.last))
        {
            return None;
        }
        Some(first - self.first..last - self.first)
    }

    fn crop_data(data: &Arc<[Column]>, range: Range<usize>) -> Option<Arc<[Column]>> {
        if range == (0..data.len()) {
            return Some(data.clone());
        }
        Some(Arc::from(data.get(range)?))
    }

    fn gain_matches(
        self,
        old: Option<&Arc<clips::Shape>>,
        dest: Self,
        new: Option<&Arc<clips::Shape>>,
    ) -> bool {
        if self.frames == dest.frames && self.offset == dest.offset {
            return dest.same_gain(old, new);
        }
        // Region-relative automation and the fade-out origin may both move
        // during trim, even if the shape Arc itself is unchanged.
        let inactive = |g: Grid, s: &Arc<clips::Shape>| {
            let r = g.range();
            !s.affects(r.start as i64, r.end as i64, g.frames as i64)
        };
        old.is_none_or(|s| inactive(self, s)) && new.is_none_or(|s| inactive(dest, s))
    }
}

impl Entry {
    pub(super) fn reuse_projection(
        &mut self,
        source: &Source,
        rate: u32,
        shape: Option<&Arc<clips::Shape>>,
        grid: Grid,
    ) -> bool {
        if matches!(self.projection, Projection::Deferred)
            || self.rate != rate
            || self.source.file != source.file
            || self.source.channel != source.channel
            || self.source.gain != source.gain
        {
            return false;
        }
        if self.grid == grid && grid.same_gain(self.shape.as_ref(), shape) {
            return true;
        }
        match &mut self.projection {
            Projection::Pending(job) => {
                job.grid.subset(grid).is_some()
                    && job.grid.gain_matches(job.shape.as_ref(), grid, shape)
            }
            Projection::Ready(Ok(data)) => {
                let Some(range) = self.grid.subset(grid) else {
                    return false;
                };
                if !self.grid.gain_matches(self.shape.as_ref(), grid, shape) {
                    return false;
                }
                let Some(crop) = Grid::crop_data(data, range) else {
                    return false;
                };
                *data = crop;
                true
            }
            Projection::Ready(Err(_)) | Projection::Deferred => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Grid, Range};

    // Reference in absolute source samples, independent of phase arithmetic.
    fn intervals(g: Grid) -> Vec<Range<u128>> {
        let abs = |k| u128::from(g.offset) + u128::from(k);
        if g.trace() {
            g.range().map(|k| abs(k)..abs(k + 1)).collect()
        } else {
            (g.first..g.last)
                .map(|x| abs(g.boundary(x))..abs(g.boundary(x + 1)))
                .collect()
        }
    }

    #[test]
    fn exact_slices_and_drawn_edges_match_source_intervals() {
        let mut grids = Vec::new();
        for start in [-18, -1, 0, 2, 13] {
            for frames in [1, 11, 42] {
                for offset in [0, 1, 9] {
                    for (span, width) in [(23, 7), (46, 14), (23, 16), (23, 23), (17, 61)] {
                        if let Some(g) = Grid::crop(start, frames, (1 << 56) + offset, span, width)
                        {
                            grids.push((g, intervals(g)));
                        }
                    }
                }
            }
        }
        let mut hits = [0; 2];
        for (src, bins) in &grids {
            for (dst, expected) in &grids {
                let left = u128::from(dst.offset);
                let right = left + u128::from(dst.frames);
                let view = expected[0].start..expected.last().unwrap().end;
                let visible = bins.iter().filter(|b| {
                    left <= b.start && b.end <= right && view.start < b.end && b.start < view.end
                });
                let shown = src.preview_columns(*dst);
                assert!(bins[shown].iter().eq(visible), "{src:?} → {dst:?}");
                if let Some(slice) = src.subset(*dst) {
                    assert_eq!(&bins[slice], &expected[..], "{src:?} → {dst:?}");
                    hits[src.trace() as usize] += usize::from(src != dst);
                }
            }
        }
        eprintln!(
            "grid pairs={} nontrivial exact={hits:?}",
            grids.len().pow(2)
        );
        assert!(hits[0] > 100 && hits[1] > 100);
    }
}
