// SPDX-License-Identifier: GPL-3.0-or-later
//! Layer assignment for a saved audio playlist, before muting and cropping.
//! Semantics from Playlist::relayer, Ardour 22ed8656c2533e325322ff11831448e5123e0d4b
//! <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/playlist.cc#L2592-L2759>
//! (GPL-2.0-or-later). Preserve stable ties and stacking order, replacing
//! the fixed grid of lists with a map of occupied heights in sample time.
//! Copyright (C) 2005-2017 Paul Davis
//! Copyright (C) 2006-2016 David Robillard
//! Copyright (C) 2006 Sampo Savolainen
//! Copyright (C) 2007-2012 Carl Hetherington
//! Copyright (C) 2014-2018 Ben Loftis
//! Copyright (C) 2014-2018 Colin Fletcher
//! Copyright (C) 2014-2019 Robin Gareus
//! Copyright (C) 2015-2017 Nick Mainsbridge
//! Copyright (C) 2015 André Nusser
//! Copyright (C) 2016-2017 Tim Mayberry

use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    /// Ascending layering-index in the saved session, including manual raises.
    Manual,
    /// Later regions are above earlier ones.
    LaterHigher,
}

#[derive(Clone, Copy, Debug)]
pub struct Span {
    /// Half-open range of whole samples on the session timeline.
    pub start: i64,
    pub length: i64,
    pub index: u64,
}

/// Input is in playlist order, including disabled, muted and covered regions.
/// Result uses that same order, with layer zero at the bottom. This is
/// preparation work, never called from a process callback.
///
/// Each new region goes *above* all intersecting regions seen so far, even
/// if there is an empty layer beneath one of them. Once covered, old
/// boundaries cannot affect future answers. Each interval adds at most
/// two boundaries. A crossed interior boundary is removed exactly once,
/// so even a playlist of nested takes requires O(n log n) total work.
pub fn assign(spans: &[Span], order: Order) -> Result<Vec<u32>, &'static str> {
    if u32::try_from(spans.len()).is_err()
        || spans
            .iter()
            .any(|s| s.length <= 0 || s.start.checked_add(s.length).is_none())
    {
        return Err("invalid playlist range");
    }
    let mut sorted: Vec<_> = (0..spans.len()).collect();
    match order {
        Order::Manual => sorted.sort_by_key(|&i| spans[i].index),
        Order::LaterHigher => sorted.sort_by_key(|&i| spans[i].start),
    }
    let mut result = vec![0; spans.len()];
    let mut heights = BTreeMap::<i64, u32>::new();
    let mut covered = Vec::new();
    for i in sorted {
        let span = spans[i];
        let start = span.start;
        let end = start + span.length;
        let height_at = |t| heights.range(..=t).next_back().map_or(0, |(_, &z)| z);
        let mut layer = height_at(start);
        let after = height_at(end);
        covered.clear();
        for (&at, &z) in heights.range(start..end) {
            layer = layer.max(z);
            covered.push(at);
        }
        for at in &covered {
            heights.remove(at);
        }
        heights.insert(start, layer + 1);
        heights.insert(end, after);
        result[i] = layer;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(start: i64, length: i64, index: u64) -> Span {
        Span {
            start,
            length,
            index,
        }
    }

    #[test]
    fn adjoining_or_single_sample_and_later_ties() {
        let spans = [
            s(4, 4, 0),
            s(0, 6, 1),
            s(0, 4, 1),
            s(8, 1, 1),
            s(8, 1, 1),
            s(9, 1, 0),
        ];
        assert_eq!(assign(&spans, Order::Manual).unwrap(), [0, 1, 2, 0, 1, 0]);
        assert_eq!(
            assign(&spans, Order::LaterHigher).unwrap(),
            [1, 0, 1, 0, 1, 0]
        );
        assert!(assign(&[s(0, 0, 1)], Order::Manual).is_err());
        assert!(assign(&[s(i64::MAX, 1, 0)], Order::Manual).is_err());
        assert_eq!(assign(&[s(i64::MIN, 1, 2)], Order::Manual).unwrap(), [0]);
    }

    #[test]
    fn agrees_with_pairwise_overlap_per_region() {
        let mut state = 12345_u32;
        let mut next = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state
        };
        for _ in 0..80 {
            let spans: Vec<_> = (0..128)
                .map(|_| {
                    s(
                        i64::from(next() % 1024) - 32,
                        i64::from(next() % 97) + 1,
                        u64::from(next() % 45),
                    )
                })
                .collect();
            for order in [Order::Manual, Order::LaterHigher] {
                let mut expected = vec![0; spans.len()];
                let mut sorted: Vec<_> = (0..spans.len()).collect();
                sorted.sort_by_key(|&i| match order {
                    Order::Manual => i128::from(spans[i].index),
                    Order::LaterHigher => i128::from(spans[i].start),
                });
                for (i, &id) in sorted.iter().enumerate() {
                    let a = spans[id];
                    for &other in &sorted[..i] {
                        let b = spans[other];
                        if a.start < b.start + b.length && b.start < a.start + a.length {
                            expected[id] = expected[id].max(expected[other] + 1);
                        }
                    }
                }
                assert_eq!(assign(&spans, order).unwrap(), expected);
            }
        }
    }

    #[test]
    fn stack_of_ten_thousand_overlapping_takes() {
        let spans: Vec<_> = (0..10_000).map(|i| s(-i, 2 * i + 1, i as u64)).collect();
        let layers = assign(&spans, Order::Manual).unwrap();
        assert!(layers.iter().enumerate().all(|(i, &z)| i == z as usize));
    }
}
