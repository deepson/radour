// SPDX-License-Identifier: GPL-3.0-or-later
//! Linked FilmCraft V1 cuts have one unretimed picture track. A point is
//! identified by item, checked media revision and source tick. Splits can
//! allocate new clip IDs. Never fall back to a timestamp on a different item.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const EDGE: u32 = 1_000_000;
pub type Area = [u32; 4];
pub const FULL: Area = [0, 0, EDGE, EDGE];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameMark {
    pub source: u64,
    pub media_revision: String,
    pub source_ticks: u64,
    pub ticks_per_second: u64,
    pub frame_ticks: u64,
    pub original_insert: u64,
    pub original_frame: u64,
    /// Left, top, right, bottom in millionths of the program picture.
    pub area: Area,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Position {
    pub insert: u64,
    pub frame: u64,
    pub start: u64,
    pub end: u64,
}

fn sample(ticks: u64, rate: u32, scale: u64) -> Option<u64> {
    let n = u128::from(ticks) * u128::from(rate) + u128::from(scale / 2);
    u64::try_from(n.checked_div(u128::from(scale))?).ok()
}

// Use the same half-open lookup for the visible cursor and the reverse
// source lookup. A stale clip can still claim samples owned by its successor.
pub(super) fn clip_index(items: &[Value], pos: u64) -> Option<usize> {
    let i = items
        .partition_point(|c| c["start"].as_u64().is_some_and(|t| t <= pos))
        .checked_sub(1)?;
    (pos < items[i]["end"].as_u64()?).then_some(i)
}

struct SourceRange {
    source: u64,
    first: u64,
    end: u64,
    row: usize,
}

/// Temporary lookup for checking a list of notes in one snapshot. The
/// source intervals of V1 splits can occur in any order on the timeline.
/// Overlaps need the full ambiguity checks in FrameMark::locate.
pub struct FrameIndex<'a> {
    film: &'a Value,
    ranges: Vec<SourceRange>,
}

impl<'a> FrameIndex<'a> {
    pub fn new(film: &'a Value) -> Option<Self> {
        let items = film["video"].as_array()?;
        let mut ranges = Vec::with_capacity(items.len());
        for (row, item) in items.iter().enumerate() {
            let first = item["in_ticks"].as_u64()?;
            let duration = item["duration_ticks"].as_u64().filter(|n| *n > 0)?;
            ranges.push(SourceRange {
                source: item["source"].as_u64()?,
                first,
                end: first.checked_add(duration)?,
                row,
            });
        }
        ranges.sort_unstable_by_key(|r| (r.source, r.first));
        if ranges
            .windows(2)
            .any(|p| p[0].source == p[1].source && p[0].end > p[1].first)
        {
            return None;
        }
        Some(Self { film, ranges })
    }

    pub fn locate(&self, mark: &FrameMark, rate: u32) -> Option<Position> {
        let i = self
            .ranges
            .partition_point(|r| (r.source, r.first) <= (mark.source, mark.source_ticks))
            .checked_sub(1)?;
        let range = &self.ranges[i];
        if range.source != mark.source || mark.source_ticks >= range.end {
            return None;
        }
        // Keep the same media, timebase and ownership checks as a single
        // seek. The index only narrows the set of possible candidates.
        mark.locate_rows(self.film, rate, std::iter::once(range.row))
    }
}

impl FrameMark {
    pub fn valid(&self) -> bool {
        let [l, t, r, b] = self.area;
        self.ticks_per_second > 0
            && self.frame_ticks > 0
            && self.frame_ticks <= self.ticks_per_second
            && self.media_revision.len() == 64
            && self
                .media_revision
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            && l < r
            && t < b
            && r <= EDGE
            && b <= EDGE
            && self.original_frame.checked_mul(self.frame_ticks).is_some()
    }

    pub fn at(film: &Value, here: i64, rate: u32, area: Area) -> Option<Self> {
        let row = picture(film, here, rate)?;
        let mark = Self {
            original_insert: row["insert"].as_u64()?,
            original_frame: row["frame"].as_u64()?,
            source: row["source"].as_u64()?,
            media_revision: row["media_revision"].as_str()?.to_owned(),
            source_ticks: row["source_ticks"].as_u64()?,
            ticks_per_second: row["ticks_per_second"].as_u64()?,
            frame_ticks: row["frame_ticks"].as_u64()?,
            area,
        };
        let pos = mark.locate(film, rate)?;
        (pos.insert == mark.original_insert && pos.frame == mark.original_frame).then_some(mark)
    }

    /// The V1 editor splits, moves and trims. It does not duplicate items.
    /// Refuse ambiguous copies, off-grid starts and incompatible timebases.
    pub fn locate(&self, film: &Value, rate: u32) -> Option<Position> {
        self.locate_rows(film, rate, 0..film["video"].as_array()?.len())
    }

    fn locate_rows(
        &self,
        film: &Value,
        rate: u32,
        rows: impl Iterator<Item = usize>,
    ) -> Option<Position> {
        if !self.valid()
            || rate == 0
            || film["rate"] != rate
            || film["ticks_per_second"] != self.ticks_per_second
            || film["frame_ticks"] != self.frame_ticks
        {
            return None;
        }
        let mut found = None;
        let items = film["video"].as_array()?;
        for index in rows {
            let clip = items.get(index)?;
            if clip["source"] != self.source {
                continue;
            }
            let Some(delta) = self.source_ticks.checked_sub(clip["in_ticks"].as_u64()?) else {
                continue;
            };
            let duration = clip["duration_ticks"].as_u64()?;
            if delta >= duration {
                continue;
            }
            if found.is_some() || clip["media_revision"].as_str()? != self.media_revision {
                return None;
            }
            let ticks = clip["ticks"].as_u64()?.checked_add(delta)?;
            if !ticks.is_multiple_of(self.frame_ticks) {
                return None;
            }
            let start = sample(ticks, rate, self.ticks_per_second)?;
            let end = sample(
                ticks.checked_add(self.frame_ticks.min(duration - delta))?,
                rate,
                self.ticks_per_second,
            )?;
            if start >= end
                || start < clip["start"].as_u64()?
                || end > film["end"].as_u64()?
                || clip_index(items, start)? != index
                || clip_index(items, end - 1)? != index
            {
                return None;
            }
            found = Some(Position {
                insert: clip["id"].as_u64()?,
                frame: ticks / self.frame_ticks,
                start,
                end,
            });
        }
        found
    }
}

pub fn picture(film: &Value, sample: i64, rate: u32) -> Option<Value> {
    let pos = u64::try_from(sample).ok()?;
    if pos >= film["end"].as_u64()? || film["rate"].as_u64()? != u64::from(rate) {
        return None;
    }
    let scale = film["ticks_per_second"].as_u64().filter(|n| *n > 0)?;
    let period = film["frame_ticks"].as_u64()?;
    // Last absolute frame boundary whose nearest audio sample is <= pos.
    // The strict half-sample edge avoids attributing the previous sample to
    // the next picture at 30000/1001 fps. Don't accumulate rounded durations.
    let top = (u128::from(pos) * 2 + 1)
        .checked_mul(u128::from(scale))?
        .checked_sub(1)?;
    let unit = u128::from(period) * 2 * u128::from(rate);
    let frame = u64::try_from(top.checked_div(unit)?).ok()?;
    let ticks = frame.checked_mul(period)?;
    let items = film["video"].as_array()?;
    let clip = &items[clip_index(items, pos)?];
    let delta = ticks.checked_sub(clip["ticks"].as_u64()?)?;
    if delta >= clip["duration_ticks"].as_u64()? {
        return None;
    }
    let source_ticks = clip["in_ticks"].as_u64()?.checked_add(delta)?;
    Some(
        json!({"frame":frame,"frame_ticks":period,"ticks_per_second":scale,
                "media_revision":clip["media_revision"],"insert":clip["id"],"source":clip["source"],"source_ticks":source_ticks}),
    )
}

#[cfg(test)]
mod tests {
    use super::{FULL, FrameMark, json, picture};
    const UNIT: u64 = 8_475_667_200;
    fn cut() -> serde_json::Value {
        json!({"rate":48000,"ticks_per_second":254016000000u64,"frame_ticks":UNIT,
        "end":8008,"video":[
            {"id":1,"source":10,"start":0,"end":3203,"ticks":0,"in_ticks":UNIT*7,"duration_ticks":UNIT*2, "media_revision":"1".repeat(64)},
            {"id":2,"source":11,"start":3203,"end":8008,"ticks":UNIT*2,"in_ticks":UNIT*12,"duration_ticks":UNIT*3, "media_revision":"2".repeat(64)}
        ]})
    }
    #[test]
    fn indexed_and_linear_positions_agree_across_reordered_split_boundaries() {
        use super::FrameIndex;
        let revision = "1".repeat(64);
        let clips: Vec<_> = (0..4096u64)
            .map(|i| {
                json!({
                    "start":i*1920, "end":(i+1)*1920, "ticks":i*1000,
                    "duration_ticks":1000, "in_ticks":(4095-i)*1000, "id":i+1,
                    "source":1, "media_revision":revision
                })
            })
            .collect();
        let film = json!({"rate":48000,"frame_ticks":1000,"ticks_per_second":25000,"end":4096*1920,"video":clips});
        let index = FrameIndex::new(&film).unwrap();
        let mut mark = FrameMark::at(&film, 0, 48000, FULL).unwrap();
        for i in (0..4096u64).step_by(8) {
            mark.source_ticks = i * 1000;
            let position = index.locate(&mark, 48000);
            assert_eq!(position, mark.locate(&film, 48000));
            assert_eq!(position.unwrap().frame, 4095 - i);
        }
        for tick in [1, 999, 4096000, u64::MAX] {
            mark.source_ticks = tick;
            assert_eq!(index.locate(&mark, 48000), None);
        }
        mark.source_ticks = 0;
        assert_eq!(index.locate(&mark, 44100), None);
        mark.media_revision = "2".repeat(64);
        assert_eq!(index.locate(&mark, 48000), None);
    }

    #[test]
    fn repeated_or_incomplete_sources_require_the_full_lookup() {
        use super::FrameIndex;
        let mut film = cut();
        let mark = FrameMark::at(&film, 0, 48000, FULL).unwrap();
        let index = FrameIndex::new(&film).unwrap();
        assert_eq!(index.locate(&mark, 48000), mark.locate(&film, 48000));
        film["video"][1]["source"] = json!(10);
        film["video"][1]["in_ticks"] = json!(UNIT * 7);
        assert!(FrameIndex::new(&film).is_none());
        assert_eq!(mark.locate(&film, 48000), None);
        for value in [json!(null), json!(u64::MAX)] {
            film["video"][1]["in_ticks"] = value;
            assert!(FrameIndex::new(&film).is_none());
        }
    }

    #[test]
    fn survives_split_and_move_but_not_a_replacement_or_guess() {
        let mut f = cut();
        let mark = FrameMark::at(&f, 4804, 48000, [123, 456, 900000, 900001]).unwrap();
        assert_eq!(mark.source, 11);
        assert_eq!(mark.original_frame, 2);
        let before = mark.locate(&f, 48000).unwrap();
        assert_eq!((before.start, before.end), (3203, 4805));
        assert_eq!(mark.source_ticks, 12 * UNIT);
        let mut piece = f["video"][1].clone();
        piece["id"] = json!(5);
        piece["ticks"] = json!(0);
        piece["start"] = json!(0);
        piece["end"] = json!(1602);
        piece["duration_ticks"] = json!(UNIT);
        f["video"].as_array_mut().unwrap().insert(0, piece);
        assert!(mark.locate(&f, 48000).is_none());
        f["video"].as_array_mut().unwrap().truncate(1);
        let moved = mark.locate(&f, 48000).unwrap();
        assert_eq!(
            (moved.insert, moved.frame, moved.start, moved.end),
            (5, 0, 0, 1602)
        );
        for (field, value) in [
            ("source", json!(10)),
            ("in_ticks", json!(UNIT * 11)),
            ("media_revision", json!("3".repeat(64))),
            ("ticks", json!(1)),
        ] {
            let mut changed = f.clone();
            changed["video"][0][field] = value;
            assert!(mark.locate(&changed, 48000).is_none());
        }
        f["video"] = json!([]);
        assert!(mark.locate(&f, 48000).is_none());
    }
    #[test]
    fn checked_marks_reject_unsafe_coordinates_and_incomplete_timing() {
        let mut f = cut();
        assert!(FrameMark::at(&f, 0, 48000, FULL).is_some());
        for rect in [
            [0, 0, 0, 1],
            [0, 2, 1, 1],
            [0, 0, 1000001, 1],
            [0, 0, 1, 1000001],
        ] {
            assert!(FrameMark::at(&f, 0, 48000, rect).is_none());
        }
        for field in ["rate", "frame_ticks", "ticks_per_second", "end"] {
            let mut invalid = f.clone();
            invalid[field] = json!(0);
            assert!(FrameMark::at(&invalid, 0, 48000, FULL).is_none());
        }
        f["video"][0]["media_revision"] = json!(null);
        assert!(FrameMark::at(&f, 0, 48000, FULL).is_none());
    }

    #[test]
    fn exact_edges_offsets_and_cut_end() {
        let unit = 8_475_667_200u64;
        let film = json!({"rate":48000,"ticks_per_second":254016000000u64,"frame_ticks":unit,
        "end":8008,"video":[
            {"id":1,"source":10,"start":0,"end":3203,"ticks":0,"in_ticks":unit*7,"duration_ticks":unit*2},
            {"id":2,"source":11,"start":3203,"end":8008,"ticks":unit*2,"in_ticks":unit*12,"duration_ticks":unit*3}
        ]});
        for (frame, at) in [0, 1602, 3203, 4805, 6406].into_iter().enumerate() {
            let row = picture(&film, at, 48000).unwrap();
            assert_eq!(row["frame"], frame);
            if frame > 0 {
                assert_eq!(picture(&film, at - 1, 48000).unwrap()["frame"], frame - 1);
            }
            assert_eq!(row["insert"], if frame < 2 { 1 } else { 2 });
            let offset = if frame < 2 { 7 } else { 10 };
            assert_eq!(row["source_ticks"], unit * (frame as u64 + offset));
        }
        assert!(picture(&film, -1, 48000).is_none());
        assert!(picture(&film, 0, 44100).is_none());
        assert!(picture(&film, 8008, 48000).is_none());
        let mut broken = film;
        broken["frame_ticks"] = json!(0);
        assert!(picture(&broken, 0, 48000).is_none());
    }
}
