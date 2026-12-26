// SPDX-License-Identifier: GPL-3.0-or-later
//! Ardour stores discontinuities in source samples, before region trims.
//! Like Region::captured_xruns, combine channel positions, then intersect
//! with the current (possibly still being dragged) half-open source range.
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, Default)]
pub(crate) struct CaptureMarks(Option<Arc<[i64]>>);

impl CaptureMarks {
    pub(super) fn read(text: &str) -> Self {
        let mut points = text
            .split_whitespace()
            .map_while(|s| s.parse::<i64>().ok())
            .filter(|&x| x >= 0)
            .collect::<Vec<_>>();
        points.sort_unstable();
        points.dedup();
        Self((!points.is_empty()).then(|| points.into()))
    }

    pub(super) fn channels(map: &HashMap<String, Self>, ids: &[String]) -> Self {
        if map.is_empty() {
            return Self::default();
        }
        let mut channels = ids.iter().filter_map(|id| map.get(id)?.0.as_ref());
        let Some(first) = channels.next() else {
            return Self::default();
        };
        let mut union = None;
        for next in channels {
            if next != first {
                union
                    .get_or_insert_with(|| first.to_vec())
                    .extend_from_slice(next);
            }
        }
        if let Some(mut all) = union {
            all.sort_unstable();
            all.dedup();
            Self(Some(all.into()))
        } else {
            Self(Some(first.clone()))
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) fn visible(&self, offset: i64, len: i64) -> &[i64] {
        let points = self.0.as_deref().unwrap_or_default();
        let first = points.partition_point(|&x| x < offset);
        let last = points.partition_point(|&x| x < offset.saturating_add(len.max(0)));
        &points[first..last]
    }

    pub(crate) fn frames(
        &self,
        offset: i64,
        len: i64,
        start: i64,
    ) -> impl Iterator<Item = i64> + '_ {
        self.visible(offset, len)
            .iter()
            .map(move |x| start.saturating_add(x - offset))
    }

    pub(crate) fn jump(
        &self,
        offset: i64,
        len: i64,
        start: i64,
        current: i64,
        next: bool,
    ) -> Option<i64> {
        let marks = self.visible(offset, len);
        let project = |x: i64| start.saturating_add(x - offset);
        let i = if next {
            marks.partition_point(|&x| project(x) <= current) % marks.len().max(1)
        } else {
            marks
                .partition_point(|&x| project(x) < current)
                .checked_sub(1)
                .unwrap_or_else(|| marks.len().saturating_sub(1))
        };
        marks.get(i).copied().map(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channels_deduplicate_and_project_against_active_trim() {
        let map = HashMap::from([
            ("a".into(), CaptureMarks::read("122 50 51\n50  320\n")),
            ("b".into(), CaptureMarks::read("-1 51 98\n122\n")),
        ]);
        let m = CaptureMarks::channels(&map, &["a".into(), "b".into(), "absent".into()]);
        assert_eq!(m.visible(50, 72), [50, 51, 98]);
        assert_eq!(m.frames(51, 72, 400).collect::<Vec<_>>(), [400, 447, 471]);
        assert!(m.visible(51, 0).is_empty());
        assert_eq!(m.frames(51, 72, 17).collect::<Vec<_>>(), [17, 64, 88]);
        assert_eq!(m.jump(51, 72, 17, 17, true), Some(64));
        assert_eq!(m.jump(51, 72, 17, 17, false), Some(88));
        assert_eq!(m.jump(51, 72, 17, 88, true), Some(17));
        assert_eq!(m.jump(51, 72, 17, 87, false), Some(64));
        assert_eq!(m.jump(123, 32, 0, 0, false), None);
    }

    #[test]
    fn empty_and_malformed_metadata_never_fabricate_markers() {
        assert!(CaptureMarks::read("").is_empty());
        assert!(CaptureMarks::read("-1 unknown 32").is_empty());
        let m = CaptureMarks::read("0\n3\ninvalid\n5");
        assert_eq!(m.visible(0, i64::MAX), [0, 3]);
        assert_eq!(m.jump(0, 1, 200, 200, true), Some(200));
    }
}
