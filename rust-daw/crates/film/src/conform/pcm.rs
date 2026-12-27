// SPDX-License-Identifier: GPL-3.0-or-later
//! Linked sound is cut on absolute host sample edges. Moving an unchanged
//! run of pictures can change the number of samples in each of its pieces.
use super::{Result, Sequence, Tick, Timebase, cut_search};
use filmcraft_project::{ItemId, TrackItem};
use std::collections::HashMap;

struct Edge {
    at: Tick,
    item: ItemId,
    source: Tick,
    offset: i64,
}

pub(super) struct Pcm {
    // V1 audio ranges are sorted, nonempty and mutually exclusive.
    anchors: HashMap<Tick, Tick>,
    units: Timebase,
    rate: u64,
    next: Option<Edge>,
}

impl Pcm {
    /// Record the unrounded source anchors before the edit. Only follow
    /// matched partners in a single lane, never independent sound.
    pub fn new(q: &Sequence, units: Timebase, rate: u64) -> Result<Self> {
        let mut pcm = Self {
            anchors: HashMap::new(),
            units,
            rate,
            next: None,
        };
        let video = &q.video_tracks[0].items;
        let mut from = cut_search(video, |v| v.end());
        for tr in &q.audio_tracks {
            let mut previous: Option<(&TrackItem, Tick)> = None;
            for c in &tr.items {
                let prior = previous.take();
                let Some(v) = video.get(from(c.start)).filter(|v| {
                    c.link.is_some()
                        && c.link == v.link
                        && c.item == v.item
                        && c.start == v.start
                        && c.duration == v.duration
                }) else {
                    continue;
                };
                if c.source_in != v.source_in {
                    let Some((prev, source_end)) = prior else {
                        continue;
                    };
                    if prev.item != c.item
                        || prev.end() != c.start
                        || source_end != v.source_in
                        || !pcm.was_correction(prev, c, v, q.settings.sample_rate)?
                    {
                        continue;
                    }
                }
                pcm.anchors.insert(c.start, v.source_in);
                previous = Some((c, units.rebase(v.end(), v.start, v.source_in)));
            }
        }
        Ok(pcm)
    }

    /// The project does not store the former host rate separately. Accept
    /// a prior correction only if the old playlist reproduces it exactly,
    /// including its persisted tick representation. Keep other slips.
    fn was_correction(
        &self,
        prev: &TrackItem,
        c: &TrackItem,
        v: &TrackItem,
        sequence_rate: u32,
    ) -> Result<bool> {
        let common = (0..=4).flat_map(|n| [44_100 << n, 48_000 << n]);
        for r in [self.rate, u64::from(sequence_rate), 32_000]
            .into_iter()
            .chain(common)
        {
            let sample = |t| self.units.sample(t, r);
            let end = sample(prev.source_in)? + sample(prev.end())? - sample(prev.start)?;
            if Tick::from_units(end, r as i64) == c.source_in && end != sample(v.source_in)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn start_lane(&mut self) {
        self.next = None;
    }

    pub fn place(&mut self, c: &TrackItem, lo: Tick, piece: &mut TrackItem) -> Result<()> {
        let sample = |t| self.units.sample(t, self.rate);
        let previous = self.next.take();
        // A trim must retain the exact original slice. For a whole
        // detached piece keep the original offset, even below one sample.
        let mut offset = sample(c.source_in)? + sample(lo)? - sample(c.start)?;
        if let Some(&anchor) = self.anchors.get(&c.start) {
            let source = self.units.rebase(lo, c.start, anchor);
            if let Some(prev) = previous
                && prev.at == piece.start
                && prev.item == c.item
                && prev.source == source
            {
                offset = prev.offset;
            } else if lo == c.start {
                // Starting a new run discards the old neighbour's phase.
                offset = sample(source)?;
            }
            piece.source_in = source;
            let len = sample(piece.end())? - sample(piece.start)?;
            self.next = Some(Edge {
                at: piece.end(),
                item: c.item,
                source: self.units.rebase(piece.end(), piece.start, source),
                offset: offset + len,
            });
        }
        if sample(piece.source_in)? != offset {
            piece.source_in = Tick::from_units(offset, self.rate as i64);
        }
        Ok(())
    }
}
