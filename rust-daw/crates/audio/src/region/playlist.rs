// SPDX-License-Identifier: GPL-3.0-or-later
//! Sample-aligned, non-FX AudioPlaylist::read and AudioRegion::body_range
//! (Ardour 22ed8656, libs/ardour/audio_playlist.cc and audioregion.cc).
//! See CREDITS.md. Compile the visibility mask when editing, not when reading.
//! Build and finally release a plan outside the audio callback.
//! Copyright (C) 2005-2017 Paul Davis, 2006-2012 David Robillard,
//! 2006 Jesse Chappell, 2006 Sampo Savolainen, 2007-2012 Carl Hetherington,
//! 2011-2012 Ben Loftis, 2012-2019 Robin Gareus, 2016 Tim Mayberry,
//! 2016-2017 Nick Mainsbridge.
use super::PreparedRegion;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Bound::Excluded;

/// One entry in original playlist order. Audibility includes both mute and
/// solo-selection. Disabled fades still define the coverage of the body.
pub struct Placement {
    pub start: i64,
    pub layer: u32,
    pub audible: bool,
    pub fades: [i64; 2],
    pub region: PreparedRegion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError<E> {
    InvalidBlock,
    Source {
        index: usize,
        error: E,
    },
    ShortRead {
        index: usize,
        expected: usize,
        actual: usize,
    },
    Region {
        index: usize,
        reason: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Segment {
    start: i64,
    end: i64,
    index: usize,
}

/// Union of opaque bodies. Always disjoint, with touching intervals coalesced.
#[derive(Default)]
struct Mask(BTreeMap<i64, i64>);
impl Mask {
    fn add(&mut self, mut a: i64, mut b: i64) {
        if a >= b {
            return;
        }
        if let Some((&x, &y)) = self.0.range(..=a).next_back()
            && y >= a
        {
            if y >= b {
                return;
            }
            a = x;
        }
        while let Some((&x, &y)) = self.0.range(a..=b).next() {
            b = b.max(y);
            self.0.remove(&x);
        }
        self.0.insert(a, b);
    }

    fn subtract(
        &self,
        whole: Segment,
        limit: usize,
        into: &mut Vec<Segment>,
    ) -> Result<(), &'static str> {
        let mut cursor = self
            .0
            .range(..=whole.start)
            .next_back()
            .map_or(whole.start, |(_, &end)| whole.start.max(end));
        if cursor >= whole.end {
            return Ok(());
        }
        let mut emit = |start, end| {
            if start < end {
                if into.len() >= limit {
                    return Err("playlist exceeds segment budget");
                }
                into.push(Segment {
                    start,
                    end,
                    ..whole
                });
            }
            Ok(())
        };
        for (&start, &end) in self.0.range((Excluded(whole.start), Excluded(whole.end))) {
            emit(cursor, start)?;
            cursor = end;
        }
        emit(cursor, whole.end)
    }
}

/// A flat preorder tree. Leaves retain Ardour's exact floating-point mixing
/// order. Jump past entire groups of clips on a seek using the range of a
/// subtree. Do not subdivide a read at unrelated edges: that would change
/// Evoral's interpolation over the block.
struct Node {
    span: Segment,
    next: usize,
}
fn index(nodes: &mut Vec<Node>, segs: &[Segment]) {
    let pos = nodes.len();
    nodes.push(Node {
        span: segs[0],
        next: pos + 1,
    });
    if segs.len() > 1 {
        let (a, b) = segs.split_at(segs.len() / 2);
        index(nodes, a);
        let right = nodes.len();
        index(nodes, b);
        let left = nodes[pos + 1].span;
        let other = nodes[right].span;
        nodes[pos] = Node {
            span: Segment {
                start: left.start.min(other.start),
                end: left.end.max(other.end),
                index: usize::MAX,
            },
            next: nodes.len(),
        };
    }
}

pub struct PreparedPlaylist {
    pub(super) regions: Vec<Placement>,
    nodes: Vec<Node>,
}

impl PreparedPlaylist {
    /// Exact for sample-aligned sources and edges without effect tails.
    /// The caller sets a fragment cap. Pathological overlaps fail at prepare
    /// time instead of silently omitting clips or growing an unbounded plan.
    pub fn new(regions: Vec<Placement>, limit: usize) -> Result<Self, &'static str> {
        let mut sorted = Vec::new();
        for (i, p) in regions.iter().enumerate() {
            let r = &p.region;
            if p.start < 0
                || p.start.checked_add(r.length).is_none()
                || r.ticks != regions[0].region.ticks
                || p.fades.iter().zip(&r.edges).any(|(&len, edge)| {
                    len < 0
                        || len > r.length
                        || edge.as_ref().is_some_and(|e| e.end - e.start != len)
                })
            {
                return Err("invalid playlist placement");
            }
            if p.audible {
                sorted.push(i)
            }
        }
        sorted.sort_unstable_by_key(|&i| (Reverse(regions[i].layer), regions[i].start, i));
        let mut mask = Mask::default();
        let mut segments = Vec::new();
        for i in sorted {
            let p = &regions[i];
            let end = p.start + p.region.length;
            mask.subtract(
                Segment {
                    start: p.start,
                    end,
                    index: i,
                },
                limit,
                &mut segments,
            )?;
            if p.region.opaque {
                // timepos_t::increment() on audio time is one sample. Add
                // the whole body: the already-covered parts are in the union.
                let a = p.start + p.fades[0];
                let b = end - p.fades[1];
                if a < b {
                    mask.add(a + 1, b)
                }
            }
        }
        segments.reverse();
        let mut nodes = Vec::with_capacity(segments.len().saturating_mul(2));
        if !segments.is_empty() {
            index(&mut nodes, &segments)
        }
        Ok(Self { regions, nodes })
    }

    pub fn segment_count(&self) -> usize {
        self.nodes.len().div_ceil(2)
    }

    /// Fill one channel. The supplied source reader receives the original
    /// region index, offset within that region and a slice of the exact size.
    /// Source start offsets and channel mapping belong to that reader.
    /// Invalid buffers are untouched. A failed or short read silences the
    /// entire output and is reported to the caller. No I/O, allocation or
    /// locking here. The callback has to uphold the same contract for RT use.
    pub fn read<E>(
        &self,
        start: i64,
        output: &mut [f32],
        source: &mut [f32],
        gain: &mut [f32],
        mut load: impl FnMut(usize, i64, &mut [f32]) -> Result<usize, E>,
    ) -> Result<(), ReadError<E>> {
        let n = output.len();
        if start < 0 || n > i32::MAX as usize || source.len() < n || gain.len() < n {
            return Err(ReadError::InvalidBlock);
        }
        let end = start.checked_add(n as i64).ok_or(ReadError::InvalidBlock)?;
        if n == 0 {
            return Ok(());
        }
        output.fill(0.);
        let mut i = 0;
        while let Some(node) = self.nodes.get(i) {
            let span = node.span;
            if span.start >= end || span.end <= start {
                i = node.next;
                continue;
            }
            i += 1;
            if node.next != i {
                continue;
            }
            let index = span.index;
            let p = &self.regions[index];
            let lo = start.max(span.start);
            let hi = end.min(span.end);
            let offset = lo - p.start;
            let count = (hi - lo) as usize;
            let buf = &mut source[..count];
            match load(index, offset, buf) {
                Err(error) => {
                    output.fill(0.);
                    return Err(ReadError::Source { index, error });
                }
                Ok(actual) if actual != count => {
                    output.fill(0.);
                    return Err(ReadError::ShortRead {
                        index,
                        expected: count,
                        actual,
                    });
                }
                Ok(_) => {}
            }
            if let Err(reason) = p.region.mix(
                offset,
                buf,
                &mut output[(lo - start) as usize..(hi - start) as usize],
                gain,
            ) {
                output.fill(0.);
                return Err(ReadError::Region { index, reason });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::RegionControls;
    fn clip(start: i64, length: i64, layer: u32, opaque: bool, scale: f32) -> Placement {
        let region = PreparedRegion::new(RegionControls {
            length,
            ticks_per_sample: 5880,
            scale,
            opaque,
            envelope: None,
            fade_in: None,
            fade_out: None,
        })
        .unwrap();
        Placement {
            start,
            layer,
            audible: true,
            fades: [0, 0],
            region,
        }
    }
    #[test]
    fn union_matches_per_sample_mask_across_many_nested_and_touching_intervals() {
        let mut mask = Mask::default();
        let mut visible = [true; 512];
        let mut gaps = Vec::new();
        for index in 0..250 {
            let a = (31 * index) % 500;
            let b = a + index % 13;
            mask.add(a as i64, b as i64);
            visible[a..b].fill(false);
            for (lo, hi) in [(0, 512), (a.saturating_sub(31), b), (100, 377)] {
                gaps.clear();
                mask.subtract(
                    Segment {
                        index,
                        start: lo as i64,
                        end: hi as i64,
                    },
                    512,
                    &mut gaps,
                )
                .unwrap();
                let mut expected = visible;
                expected[..lo].fill(false);
                expected[hi..].fill(false);
                let mut got = [false; 512];
                for seg in &gaps {
                    assert_eq!(seg.index, index);
                    got[seg.start as usize..seg.end as usize].fill(true);
                }
                assert_eq!(got, expected);
            }
        }
    }

    #[test]
    fn coverage_preserves_active_edges_muted_clips_and_zero_gain() {
        let mut front = clip(4, 8, 2, true, 0.);
        front.fades = [1, 2];
        let mut muted = clip(0, 16, 3, true, 1.);
        muted.audible = false;
        let entries = vec![
            clip(1, 14, 0, true, 1.),
            clip(2, 12, 1, false, 0.5),
            front,
            muted,
        ];
        let plan = PreparedPlaylist::new(entries, 5).unwrap();
        assert_eq!(plan.segment_count(), 5);
        let mut reads = vec![];
        let mut out = [99.; 16];
        plan.read(0, &mut out, &mut [0.; 16], &mut [0.; 16], |i, at, buf| {
            reads.push((i, at, buf.len()));
            buf.fill(i as f32 + 1.);
            Ok::<_, ()>(buf.len())
        })
        .unwrap();
        assert_eq!(
            out,
            [
                0., 1., 2., 2., 0., 0., 0., 0., 0., 0., 0., 0., 2., 2., 1., 0.
            ]
        );
        assert_eq!(
            reads,
            [(0, 9, 5), (0, 0, 5), (1, 8, 4), (1, 0, 4), (2, 0, 8)]
        );
    }

    #[test]
    fn stable_equal_layer_order_and_sample_accurate_seek() {
        let plan = PreparedPlaylist::new(
            vec![
                clip(4, 4, 0, true, 1.),
                clip(4, 4, 0, true, 1.),
                clip(2, 4, 0, true, 1.),
            ],
            10,
        )
        .unwrap();
        let mut out = [0.; 6];
        plan.read(3, &mut out, &mut [0.; 6], &mut [0.; 6], |i, at, buf| {
            for (n, v) in buf.iter_mut().enumerate() {
                *v = (i as i64 * 10 + at + n as i64) as f32
            }
            Ok::<_, ()>(buf.len())
        })
        .unwrap();
        assert_eq!(out, [21., 22., 23., 2., 3., 0.]);
    }

    #[test]
    fn bad_plans_and_partial_reads_never_leak_a_partial_mix() {
        assert!(PreparedPlaylist::new(vec![clip(i64::MAX, 8, 0, true, 1.)], 20).is_err());
        assert!(
            PreparedPlaylist::new(vec![clip(0, 16, 0, true, 1.), clip(4, 6, 1, true, 1.)], 2)
                .is_err()
        );
        let plan =
            PreparedPlaylist::new(vec![clip(0, 8, 0, true, 1.), clip(0, 8, 1, false, 1.)], 2)
                .unwrap();
        let mut out = [99.; 8];
        let bad = plan.read(0, &mut out, &mut [0.; 7], &mut [0.; 8], |_, _, _| Err(()));
        assert_eq!(bad, Err(ReadError::InvalidBlock));
        assert_eq!(out, [99.; 8]);
        let short = plan.read(0, &mut out, &mut [0.; 8], &mut [0.; 8], |i, _, buf| {
            buf.fill(1.);
            Ok::<_, ()>(buf.len() - i)
        });
        assert_eq!(
            short,
            Err(ReadError::ShortRead {
                index: 1,
                expected: 8,
                actual: 7
            })
        );
        assert_eq!(out, [0.; 8]);
        let fail = plan.read(0, &mut out, &mut [0.; 8], &mut [0.; 8], |_, _, _| Err(17));
        assert_eq!(
            fail,
            Err(ReadError::Source {
                index: 0,
                error: 17
            })
        );
        let empty = PreparedPlaylist::new(vec![], 0).unwrap();
        out.fill(99.);
        empty
            .read(0, &mut out, &mut [0.; 8], &mut [0.; 8], |_, _, _| Err(()))
            .unwrap();
        assert_eq!(out, [0.; 8]);
    }

    #[test]
    fn long_sparse_playlist_only_requests_intersections() {
        let plan = PreparedPlaylist::new(
            (0..10_000)
                .map(|i| clip(1024 * i, 512, 0, true, 1.))
                .collect(),
            10_000,
        )
        .unwrap();
        assert_eq!(plan.segment_count(), 10_000);
        let mut out = [0.; 16];
        plan.read(
            1024 * 9999 - 7,
            &mut out,
            &mut [0.; 16],
            &mut [0.; 16],
            |i, at, buf| {
                assert_eq!((i, at, buf.len()), (9999, 0, 9));
                buf.fill(1.);
                Ok::<_, ()>(buf.len())
            },
        )
        .unwrap();
        assert_eq!(out[..7], [0.; 7]);
        assert_eq!(out[7..], [1.; 9]);
    }
}
