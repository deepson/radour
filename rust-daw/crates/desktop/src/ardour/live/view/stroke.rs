// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-05. See gtk2_ardour/editor_drag.cc, FreehandLineDrag. Keep one
// ordered stroke on the UI thread, then send it once on mouse release.
use super::*;

const LIMIT: usize = 1024;
type Knot = (i64, f64);

#[derive(Clone, Default)]
pub(super) struct Stroke {
    anchor: Option<Knot>,
    points: Vec<Knot>,
    straight: bool,
}
impl Stroke {
    pub fn new(straight: bool) -> Self {
        Self {
            straight,
            ..Self::default()
        }
    }

    pub fn push(&mut self, start: Knot, now: Knot) -> bool {
        // A later viewport may map the press pixel to a different sample.
        // Keep the grab even if a straight line returns to a single point.
        let start = *self.anchor.get_or_insert(start);
        if self.points.is_empty() {
            if start.0 == now.0 {
                return false;
            }
            self.points.push(start);
        }
        let edge = self.points.last().unwrap().0;
        if self.straight {
            self.points.truncate(1);
            if now.0 == start.0 {
                self.points.clear();
                return false;
            }
        } else if now.0 == edge {
            self.points.last_mut().unwrap().1 = now.1;
            return true;
        } else if self.points.len() > 1 && (now.0 > edge) != (edge > start.0) {
            // Moving the mouse backwards never erases earlier freehand work.
            return true;
        }
        if self.points.len() == LIMIT {
            let i = self.removable();
            self.points.remove(i);
        }
        self.points.push(now);
        true
    }

    // Prefer a redundant knot nearest the tip, so a long straight run
    // moves only the endpoint. Otherwise preserve turns and step edges
    // while there are still samples on monotone slopes to simplify.
    fn removable(&self) -> usize {
        let mut best = (true, f64::INFINITY);
        let mut index = 1;
        for (i, w) in self.points.windows(3).enumerate().rev() {
            let (a, b, c) = (w[0], w[1], w[2]);
            let t = (b.0 - a.0) as f64 / (c.0 - a.0) as f64;
            let error = (b.1 - a.1 - (c.1 - a.1) * t).abs();
            if error == 0. {
                return i + 1;
            }
            let monotone = (a.1 < b.1 && b.1 < c.1) || (a.1 > b.1 && b.1 > c.1);
            let cost = (!monotone, error);
            if cost < best {
                best = cost;
                index = i + 1;
            }
        }
        index
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    fn ordered(&self) -> impl Iterator<Item = Knot> + '_ {
        let n = self.points.len();
        let reverse = n > 1 && self.points[0].0 > self.points[n - 1].0;
        (0..n).map(move |i| self.points[if reverse { n - 1 - i } else { i }])
    }

    pub fn command(&self, op: &str) -> Value {
        let (times, values) = self
            .ordered()
            .map(|(t, v)| (Value::from(t), Value::from(v)))
            .unzip();
        let mut command = json!({"op": op});
        command["times"] = Value::Array(times);
        command["values"] = Value::Array(values);
        command
    }

    pub fn preview(&self, points: &mut Vec<Knot>, end: i64, guard: i64, eval: impl Fn(i64) -> f64) {
        let first = self.points[0].0;
        let last = self.points.last().unwrap().0;
        let (a, b) = (first.min(last), first.max(last));
        // The curve and the incoming stroke are both in sample order.
        // Replace just the covered slice, including knots exactly at a and b.
        let lo = points.partition_point(|p| p.0 < a);
        let hi = points.partition_point(|p| p.0 <= b);
        // draw_curve seeds an empty list at zero before Evoral adds guards.
        let seed =
            (lo == 0 && hi == points.len() && a > 0).then(|| (0, self.ordered().next().unwrap().1));
        let prev = points[..lo].last().copied().or(seed);
        let next = points.get(hi).copied();
        // Constant extensions use surviving endpoints, never erased knots.
        let left = points[..lo].first().copied().or(next).or(seed);
        let right = points[hi..].last().copied().or(prev);
        let guard_value = |t| match (left, right) {
            (Some((first, value)), _) if t <= first => value,
            (_, Some((last, value))) if t >= last => value,
            _ => eval(t),
        };
        let before = (a >= guard && prev.is_none_or(|p| p.0 < a - guard))
            .then(|| (a - guard, guard_value(a - guard)));
        let after = (guard <= end - b && next.is_none_or(|p| p.0 > b + guard))
            .then(|| (b + guard, guard_value(b + guard)));
        points.splice(
            lo..hi,
            seed.into_iter()
                .chain(before)
                .chain(self.ordered())
                .chain(after),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, Stroke, json};
    #[test]
    fn first_stroke_seeds_zero_and_guards_from_the_earliest_drawn_value() {
        for a in [1, 64, 65] {
            let mut s = Stroke::new(true);
            assert!(s.push((200, 1.), (a, 0.25)));
            for mut points in [vec![], vec![(80, 0.5), (125, 0.)]] {
                s.preview(&mut points, 264, 64, |_| 0.75);
                let mut expected = vec![(0, 0.25)];
                if a > 64 {
                    expected.push((a - 64, 0.25));
                }
                expected.extend([(a, 0.25), (200, 1.), (264, 0.25)]);
                assert_eq!(points, expected);
                assert_eq!(s.command("x")["times"], json!([a, 200]));
            }
        }
    }

    #[test]
    fn guards_use_the_last_surviving_value_at_the_right_boundary() {
        let mut s = Stroke::new(false);
        assert!(s.push((150, 0.5), (200, 1.)));
        let mut points = vec![(0, 0.125), (170, 0.75)];
        s.preview(&mut points, 263, 64, |_| 0.75);
        assert_eq!(points, [(0, 0.125), (86, 0.125), (150, 0.5), (200, 1.)]);
    }

    #[test]
    fn preview_replaces_an_inclusive_slice_in_place_without_duplicate_guards() {
        for guard in [1, 64] {
            let from = (100, 0.25);
            let to = (200, 0.75);
            for (start, end) in [(from, to), (to, from)] {
                let mut s = Stroke::default();
                assert!(s.push(start, (150, 1.)));
                assert!(s.push(start, end));
                let mut points = vec![
                    (0, 1.),
                    (100 - guard, 0.5),
                    (100, 0.),
                    (125, 0.),
                    (175, 0.),
                    (200, 0.),
                    (300, 1.),
                    (400, 0.),
                ];
                let base = points.as_ptr();
                s.preview(&mut points, 400, guard, |t| {
                    assert_eq!(t, 200 + guard);
                    0.125
                });
                assert_eq!(points.as_ptr(), base);
                assert_eq!(
                    points,
                    [
                        (0, 1.),
                        (100 - guard, 0.5),
                        from,
                        (150, 1.),
                        to,
                        (200 + guard, 0.125),
                        (300, 1.),
                        (400, 0.),
                    ]
                );
            }
        }
    }

    #[test]
    fn reversed_sweep_stays_ordered_and_keeps_guards() {
        let mut s = Stroke::new(false);
        let a = (800, 0.);
        for p in [(730, 1.), (730, 0.5), (780, 1.), (580, 1.)] {
            assert!(s.push(a, p));
        }
        let mut original = vec![(0, 0.), (560, 1.), (644, 0.), (1000, 1.)];
        s.preview(&mut original, 1000, 64, |_| 0.1);
        assert_eq!(
            original,
            [
                (0, 0.),
                (560, 1.),
                (580, 1.),
                (730, 0.5),
                (800, 0.),
                (864, 0.1),
                (1000, 1.)
            ]
        );
        assert_eq!(s.command("x")["times"], json!([580, 730, 800]));
    }
    #[test]
    fn line_can_reverse_and_freehand_is_bounded() {
        let mut line = Stroke::new(true);
        let a = (800, 1.);
        for p in [(440, 0.), (980, 1.), (210, 0.)] {
            line.push(a, p);
        }
        assert_eq!(line.command("x")["times"], json!([210, 800]));
        let mut s = Stroke::default();
        for i in 1..=1400 {
            s.push(a, (800 + i, if i == 340 { 0. } else { 1. }));
        }
        assert_eq!(s.len(), LIMIT);
        assert_eq!(s.points[0], a);
        assert_eq!(s.points.last(), Some(&(2200, 1.)));
        assert!(s.points.contains(&(1140, 0.)));
    }

    #[test]
    fn the_first_grab_survives_viewport_changes_and_crossings() {
        let start = (100, 0.25);
        let shifted = (200, 0.75);
        let mut free = Stroke::default();
        assert!(free.push(start, (130, 0.5)));
        for time in [120, 100, 80, 0] {
            assert!(free.push(shifted, (time, 0.)));
            assert_eq!(free.points, [start, (130, 0.5)]);
        }
        assert!(free.push(shifted, (130, 1.)));
        assert!(free.push(shifted, (160, 0.)));
        assert_eq!(free.points, [start, (130, 1.), (160, 0.)]);

        let mut straight = Stroke::new(true);
        assert!(straight.push(start, (140, 1.)));
        assert!(!straight.push(shifted, (100, 0.5)));
        assert_eq!(straight.len(), 0);
        assert!(straight.push(shifted, (0, 0.)));
        assert_eq!(straight.ordered().collect::<Vec<_>>(), [(0, 0.), start]);
        assert!(straight.push(shifted, (200, 1.)));
        assert_eq!(straight.ordered().collect::<Vec<_>>(), [start, (200, 1.)]);
    }

    #[test]
    fn long_strokes_keep_one_sample_turns_and_both_endpoints() {
        let base = 51_840_000_000;
        for direction in [-1, 1] {
            let at = |i: i64| base + direction * i;
            let mut s = Stroke::default();
            let start = (at(0), 0.);
            for i in 1..=1400 {
                let value = match i {
                    63 | 65 => 0.5,
                    64 => 0.53125,
                    _ => [0., 0.375, 0.625, 1.][i as usize % 4],
                };
                assert!(s.push(start, (at(i), value)));
                assert!(s.len() <= LIMIT);
            }
            assert!(s.push(start, (at(1400), 0.125)));
            assert_eq!(s.points[0], start);
            assert_eq!(s.points.last(), Some(&(at(1400), 0.125)));
            assert!(
                s.points
                    .windows(3)
                    .any(|p| p == [(at(63), 0.5), (at(64), 0.53125), (at(65), 0.5)])
            );
            let ordered: Vec<_> = s.ordered().collect();
            assert!(ordered.windows(2).all(|p| p[0].0 < p[1].0));
            let cmd = s.command("clip.fx_curve_draw");
            assert_eq!(cmd["op"], "clip.fx_curve_draw");
            assert_eq!(cmd["times"].as_array().unwrap().len(), ordered.len());
            assert_eq!(cmd["values"].as_array().unwrap().len(), ordered.len());
            for (i, (t, v)) in ordered.into_iter().enumerate() {
                assert_eq!(cmd["times"][i], t);
                assert_eq!(cmd["values"][i], v);
            }
        }
    }
}
