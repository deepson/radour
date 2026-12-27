// SPDX-License-Identifier: GPL-3.0-or-later
//! Retain shaped PCM for repeated crops. The pixel grid is deliberately not
//! part of the key. We still reduce every new column on its exact boundaries.
use super::{
    Arc, Block, Grid, Job, Result,
    clips::{Curve, Shape},
};
use std::sync::Weak;

impl Curve {
    // At a sample, linear, step and gain interpolation use the two adjacent
    // events. A monotone spline also uses one neighbour on each side for its
    // tangents. Keep those, including fractional knots and endpoint status.
    pub(super) fn same_window(&self, other: &Self, a: i64, b: i64) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        if self.mode != other.mode || self.upper != other.upper {
            return false;
        }
        if [self, other]
            .into_iter()
            .any(|c| !c.knots.is_empty() && c.knots.len() != c.points.len())
        {
            return self == other;
        }
        let pad = if self.mode == "spline" { 2 } else { 1 };
        let window = |c: &Self| {
            let first = c.after(a);
            let start = first.saturating_sub(pad);
            let end = (c.after(b - 1) + pad).min(c.points.len());
            (first - start, start..end)
        };
        let (ix, r) = window(self);
        let (iy, s) = window(other);
        ix == iy
            && self.points[r.clone()] == other.points[s.clone()]
            && (self.knots.is_empty() && other.knots.is_empty()
                || !self.knots.is_empty()
                    && !other.knots.is_empty()
                    && self.knots[r] == other.knots[s])
    }
}

fn lane_eq(x: &Option<(i64, Arc<Curve>)>, y: &Option<(i64, Arc<Curve>)>, a: i64, b: i64) -> bool {
    match (x, y) {
        (None, None) => true,
        (Some((t, c)), Some((u, d))) => t == u && c.same_window(d, t + a, t + b),
        _ => false,
    }
}
fn same_gain(x: &Shape, y: &Shape, a: i64, b: i64, len: i64) -> bool {
    if std::ptr::eq(x, y) {
        return true;
    }
    if x.enabled != y.enabled
        || (x.enabled && !x.env.same_window(&y.env, a, b))
        || !lane_eq(&x.fader, &y.fader, a, b)
        || !lane_eq(&x.trim, &y.trim, a, b)
    {
        return false;
    }
    let input = |s: &Shape| s.fades && s.in_on && a < s.fade_in.len();
    let output = |s: &Shape| s.fades && s.out_on && b > len - s.fade_out.len();
    if input(x) != input(y) || output(x) != output(y) {
        return false;
    }
    if input(x)
        && (x.fade_in.len() != y.fade_in.len()
            || !x.fade_in.same_window(&y.fade_in, a, b.min(x.fade_in.len())))
    {
        return false;
    }
    if output(x) {
        let start = len - x.fade_out.len();
        if x.fade_out.len() != y.fade_out.len()
            || !x
                .fade_out
                .same_window(&y.fade_out, (a - start).max(0), b - start)
        {
            return false;
        }
    }
    true
}

impl Shape {
    // Preserve the order of the scalar product. A single f32 conversion
    // happens just before applying the combined gain to the decoded sample.
    pub(super) fn apply(&self, mut at: i64, len: i64, data: &mut [f32]) {
        const N: usize = 1024;
        for chunk in data.chunks_mut(N) {
            let mut buf = [1.; N];
            let g = &mut buf[..chunk.len()];
            if self.enabled {
                self.env.multiply(at, g);
            }
            if self.fades && self.in_on && at < self.fade_in.len() {
                let n = ((self.fade_in.len() - at) as usize).min(g.len());
                self.fade_in.multiply(at, &mut g[..n]);
            }
            if self.fades && self.out_on {
                let start = len - self.fade_out.len();
                let skip = (start - at).max(0) as usize;
                if skip < g.len() {
                    self.fade_out
                        .multiply(at.max(start) - start, &mut g[skip..]);
                }
            }
            if let Some((start, trim)) = &self.trim {
                trim.multiply(start + at, g);
            }
            if let Some((start, fader)) = &self.fader {
                fader.multiply(start + at, g);
            }
            for (sample, factor) in chunk.iter_mut().zip(g) {
                *sample *= *factor as f32;
            }
            at += chunk.len() as i64;
        }
    }
}

pub(super) struct Prepared {
    // One edit must not pin a separate historical automation list per block.
    shape: Weak<Shape>,
    frames: u64,
    offset: u64,
    first: usize,
    at: i64,
    pub data: Block,
}
impl Prepared {
    fn covers(&self, grid: Grid, start: usize, end: usize, shape: &Shape) -> bool {
        if self.frames != grid.frames
            || self.offset != grid.offset
            || self.first > start
            || end > self.first + self.data.data.len()
        {
            return false;
        }
        self.shape.upgrade().is_some_and(|s| {
            same_gain(
                &s,
                shape,
                self.at,
                self.at + self.data.data.len() as i64,
                self.frames as i64,
            )
        })
    }
}

pub(super) struct SourceBlock {
    pub raw: Block,
    pub prepared: Option<Prepared>,
}
impl SourceBlock {
    pub fn projection(&mut self, job: &Job, at: u64, j: usize, stop: u64) -> Result<Option<usize>> {
        let n = (self.raw.data.len() - j).min((stop - at) as usize);
        let len = job.grid.frames as i64;
        let Some(shape) = job
            .shape
            .as_ref()
            .filter(|s| s.affects(at as i64, (at + n as u64) as i64, len))
        else {
            return Ok(None);
        };
        if let Some(p) = self.prepared.as_mut()
            && p.covers(job.grid, j, j + n, shape)
        {
            p.shape = Arc::downgrade(shape);
            return Ok(Some(j - p.first));
        }
        let mut data = self.raw.data[j..j + n].to_vec();
        shape.apply(at as i64, len, &mut data);
        self.prepared = Some(Prepared {
            shape: Arc::downgrade(shape),
            frames: job.grid.frames,
            offset: job.grid.offset,
            first: j,
            at: at as i64,
            data: Block::new(data)?,
        });
        Ok(Some(0))
    }
}
