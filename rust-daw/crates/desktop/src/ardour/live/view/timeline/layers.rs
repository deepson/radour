// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-09. Same geometry and opacity rules as native Ardour.
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/streamview.cc#L615-L648
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/playlist.cc#L1932-L1952
//! The session owner chooses layers. We walk the visible spans from top
//! to bottom and keep a union of blockers instead of querying the engine
//! for every crossing. Times below are half-open sample intervals.
use super::*;
use std::collections::{BTreeMap, HashMap};
type Span = (i64, i64);

#[derive(Default)]
struct Mask(BTreeMap<i64, i64>);
impl Mask {
    fn add(&mut self, (mut a, mut b): Span) {
        if let Some((&p, &q)) = self.0.range(..=a).next_back()
            && q >= a
        {
            if q >= b {
                return;
            }
            a = p;
        }
        while let Some((&p, &q)) = self.0.range(a..=b).next() {
            self.0.remove(&p);
            b = b.max(q);
        }
        self.0.insert(a, b);
    }
    fn overlaps(&self, (a, b): Span) -> Vec<Span> {
        let lo = self.0.range(..=a).next_back().map_or(a, |(&x, _)| x);
        self.0
            .range(lo..b)
            .filter_map(|(&x, &y)| (y > a).then_some((x.max(a), y.min(b))))
            .collect()
    }
}
#[derive(Default)]
pub(super) struct Stack {
    count: u32,
    hidden: HashMap<usize, Vec<Span>>,
}
impl Stack {
    pub(super) fn project(s: &State, count: u32, visible: &[(u32, usize)]) -> Self {
        if count <= 1 {
            return Self::default();
        }
        let mut stack = Self {
            count,
            ..Default::default()
        };
        let mut mask = Mask::default();
        for group in visible.chunk_by(|a, b| a.0 == b.0).rev() {
            // Moving replicas are temporary overlays. Do not mask the
            // original until the owner commits the new layer assignment.
            if group[0].0 == u32::MAX {
                continue;
            }
            for &(_, i) in group {
                let r = &s.model.regions[i];
                let a = s.model.start(r) as i64;
                let b = a + r.frames as i64;
                if a >= b {
                    continue;
                }
                let spans = if r.state.muted {
                    vec![(a, b)]
                } else {
                    mask.overlaps((a, b))
                };
                if !spans.is_empty() {
                    stack.hidden.insert(i, spans);
                }
            }
            for &(_, i) in group {
                let r = &s.model.regions[i];
                if r.state.muted || !s.shapes.get(&r.id).is_some_and(|h| h.opaque) {
                    continue;
                }
                let a = s.model.start(r) as i64;
                if r.frames > 0 {
                    mask.add((a, a + r.frames as i64));
                }
            }
        }
        stack
    }
    pub(super) fn row(&self, layer: u32) -> (f32, f32) {
        let n = self.count.max(1);
        let i = layer.min(n - 1);
        ((n - i - 1) as f32 / n as f32, i as f32 / n as f32)
    }
    pub(super) fn shade(
        &self,
        mut body: Div,
        index: usize,
        scale: Scale,
        left: f32,
        width: f32,
    ) -> Div {
        if let Some(spans) = self.hidden.get(&index) {
            for &(a, b) in spans {
                let x = (scale.x(a) - left).max(0.);
                let end = (scale.x(b) - left).min(width);
                if x < end {
                    body = body.child(
                        div()
                            .absolute()
                            .left(px(x))
                            .w(px(end - x))
                            .top_0()
                            .bottom_0()
                            .bg(rgba(0x505050ac)),
                    );
                }
            }
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use super::{Mask, Stack};
    #[test]
    fn coverage_matches_independent_sample_oracle() {
        let mut mask = Mask::default();
        let mut oracle = [false; 64];
        for (a, b) in [
            (31, 40),
            (60, 64),
            (9, 14),
            (14, 20),
            (11, 12),
            (30, 49),
            (19, 31),
            (0, 11),
            (48, 62),
        ] {
            mask.add((a, b));
            oracle[a as usize..b as usize].fill(true);
            for start in 0..64 {
                let end = (start + 19).min(64);
                let covered = mask.overlaps((start, end));
                for (i, &sample) in oracle.iter().enumerate() {
                    assert_eq!(
                        covered.iter().any(|&(a, b)| (a..b).contains(&(i as i64))),
                        sample && (start..end).contains(&(i as i64))
                    );
                }
            }
        }
        assert_eq!(mask.overlaps((0, 64)), [(0, 64)]);
    }
    #[test]
    fn native_layer_zero_is_at_the_bottom() {
        let stack = Stack {
            count: 3,
            ..Default::default()
        };
        assert_eq!(stack.row(0), (2. / 3., 0.));
        assert_eq!(stack.row(1), (1. / 3., 1. / 3.));
        assert_eq!(stack.row(2), (0., 2. / 3.));
        assert_eq!(Stack::default().row(4), (0., 0.));
    }
}
