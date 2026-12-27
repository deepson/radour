// SPDX-License-Identifier: GPL-3.0-or-later
//! One projection of the native rows. Sorting and searching touch only slot
//! numbers. Object IDs identify rows even when names and timestamps coincide.
use super::{Row, SharedString, Sort, natural};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Index {
    pub items: Vec<Row>,
    slots: HashMap<SharedString, usize>,
    ordered: Vec<usize>,
    visible: Vec<usize>,
    rank: Vec<usize>,
    search: Vec<String>,
}

impl Index {
    pub fn new(items: Vec<Row>) -> Self {
        let slots = items
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect();
        Self {
            slots,
            rank: vec![0; items.len()],
            items,
            ..Self::default()
        }
    }

    pub fn sort(&mut self, order: Sort, descending: bool) {
        // Always start in native order. Changing columns must not change the
        // tie-break for two different objects with the same name and start.
        self.ordered.clear();
        self.ordered.extend(0..self.items.len());
        if order == Sort::Default {
            if descending {
                self.ordered.reverse();
            }
            return;
        }
        let items = &self.items;
        self.ordered.sort_by(|&i, &j| {
            let (a, b) = (&items[i], &items[j]);
            let cmp = match order {
                Sort::Channels => a.channels.cmp(&b.channels),
                Sort::Effects => a.effects.cmp(&b.effects),
                Sort::Tags => natural(&a.tags, &b.tags),
                Sort::Position => a.at.cmp(&b.at),
                Sort::Length => a.len.cmp(&b.len),
                _ => Ordering::Equal,
            }
            .then_with(|| natural(&a.name, &b.name))
            .then(a.at.cmp(&b.at));
            if descending { cmp.reverse() } else { cmp }
        });
    }

    pub fn filter<'a>(&mut self, query: &str, routes: impl Iterator<Item = (&'a str, &'a str)>) {
        self.visible.clear();
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            self.visible.extend_from_slice(&self.ordered);
        } else {
            if self.search.is_empty() {
                self.search.extend(self.items.iter().map(|row| {
                    let mut text = row.name.to_lowercase();
                    for field in [&row.tags, &row.info] {
                        if !field.is_empty() {
                            // Browser queries exclude control characters. A
                            // match can never span disjoint fields.
                            text.push('\0');
                            text.push_str(&field.to_lowercase());
                        }
                    }
                    text
                }));
            }
            let matches: HashSet<_> = routes
                .filter(|(_, name)| name.to_lowercase().contains(&q))
                .map(|(id, _)| id)
                .collect();
            self.visible
                .extend(self.ordered.iter().copied().filter(|&i| {
                    self.search[i].contains(&q) || matches.contains(self.items[i].route.as_str())
                }));
        }
        for (rank, &i) in self.visible.iter().enumerate() {
            self.rank[i] = rank;
        }
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }

    pub fn get(&self, rank: usize) -> Option<&Row> {
        self.visible.get(rank).map(|&i| &self.items[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Row> {
        self.visible.iter().map(|&i| &self.items[i])
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        let i = *self.slots.get(id)?;
        let rank = self.rank[i];
        // An excluded slot may retain its old rank, but cannot occupy it.
        (self.visible.get(rank) == Some(&i)).then_some(rank)
    }

    pub fn reveal(
        &self,
        target: Option<&str>,
        shown: &mut Option<(SharedString, usize)>,
    ) -> Option<usize> {
        let Some((id, rank)) = target.and_then(|id| self.position(id).map(|rank| (id, rank)))
        else {
            *shown = None;
            return None;
        };
        if shown
            .as_ref()
            .is_some_and(|(previous, offset)| previous.as_str() == id && *offset == rank)
        {
            return None;
        }
        *shown = Some((id.into(), rank));
        Some(rank)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, Row, Sort};
    use super::Index;

    fn row(id: &str, name: &str, at: i64) -> Row {
        Row {
            id: id.into(),
            name: name.into(),
            at,
            ..Row::default()
        }
    }

    fn ids(index: &Index) -> Vec<&str> {
        index.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn equal_names_and_frames_remain_distinct_after_sort_and_filter() {
        let mut a = row("A", "Дубль 2", 10);
        a.len = 100;
        a.tags = "ГОЛОС".into();
        let mut b = row("B", "Дубль 2", 10);
        b.len = 42;
        b.route = "track".into();
        let mut c = row("C", "Дубль 10", 2);
        c.info = "Сцена 3".into();
        c.kind = Kind::Parent;
        let mut index = Index::new(vec![a, b, c]);
        index.sort(Sort::Length, false);
        index.filter("", std::iter::empty());
        assert_eq!(ids(&index), ["C", "B", "A"]);
        index.sort(Sort::Name, false);
        index.filter("", std::iter::empty());
        assert_eq!(ids(&index), ["A", "B", "C"]);
        assert!(index.search.is_empty());
        let keys = index.ordered.clone();
        let routes = [("track", "НИКА")];
        for (q, want) in [
            ("дубль 2", vec!["A", "B"]),
            ("  ника ", vec!["B"]),
            ("голос", vec!["A"]),
            ("сцена", vec!["C"]),
            ("2голос", vec![]),
            (" ", vec!["A", "B", "C"]),
        ] {
            index.filter(q, routes.into_iter());
            assert_eq!(ids(&index), want);
            assert_eq!(index.ordered, keys);
            for id in ["A", "B", "C"] {
                assert_eq!(index.position(id), want.iter().position(|v| *v == id));
            }
        }
        let stored = index.search[0].as_ptr();
        index.filter("ника", [("track", "Другая дорожка")].into_iter());
        assert!(ids(&index).is_empty());
        assert_eq!(index.search[0].as_ptr(), stored);
        index.sort(Sort::Name, true);
        index.filter("", std::iter::empty());
        assert_eq!(ids(&index), ["C", "A", "B"]);
    }

    #[test]
    fn reveal_tracks_the_moved_row_even_when_selection_id_did_not_change() {
        let mut shown = None;
        let mut index = Index::new(
            (0..16384)
                .map(|i| row(&i.to_string(), "Дубль", i))
                .collect(),
        );
        index.sort(Sort::Position, false);
        index.filter("", std::iter::empty());
        assert_eq!(index.reveal(Some("16383"), &mut shown), Some(16383));
        assert_eq!(index.reveal(Some("16383"), &mut shown), None);
        let mut moved = index.items;
        moved[16383].at = -1;
        moved[16383].name = "Новая запись".into();
        let mut index = Index::new(moved);
        index.sort(Sort::Position, false);
        index.filter("", std::iter::empty());
        assert_eq!(index.reveal(Some("16383"), &mut shown), Some(0));
        let clicked = index.position("16383").unwrap();
        assert_eq!(index.get(clicked).unwrap().name.as_str(), "Новая запись");
        assert_ne!(index.get(16383).unwrap().id.as_str(), "16383");
        index.filter("дубль", std::iter::empty());
        assert_eq!(index.reveal(Some("16383"), &mut shown), None);
        assert!(shown.is_none());
        assert_eq!(index.position("16383"), None);
        assert_eq!(index.position("16382"), Some(16382));
        index.filter("", std::iter::empty());
        assert_eq!(index.reveal(Some("16383"), &mut shown), Some(0));
    }
}
