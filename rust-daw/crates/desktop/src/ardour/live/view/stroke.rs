// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-05. See gtk2_ardour/editor_drag.cc, FreehandLineDrag. Keep one
// ordered stroke on the UI thread, then send it once on mouse release.
use super::*;

const LIMIT: usize = 1024;
type Knot = (i64, f64);

#[derive(Clone, Default)]
pub(super) struct Stroke {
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
            // Keep endpoints and local extrema for long strokes. Remove the
            // interior sample closest to its two-neighbour interpolation.
            let error = |s: &[Knot]| {
                let t = (s[1].0 - s[0].0) as f64 / (s[2].0 - s[0].0) as f64;
                (s[1].1 - s[0].1 - (s[2].1 - s[0].1) * t).abs()
            };
            let (i, _) = self
                .points
                .windows(3)
                .enumerate()
                .min_by(|a, b| error(a.1).total_cmp(&error(b.1)))
                .unwrap();
            self.points.remove(i + 1);
        }
        self.points.push(now);
        true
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
        let (times, values): (Vec<_>, Vec<_>) = self.ordered().unzip();
        json!({"op":op,"times":times,"values":values})
    }

    pub fn preview(&self, points: &mut Vec<Knot>, end: i64, guard: i64, eval: impl Fn(i64) -> f64) {
        let first = self.points[0].0;
        let last = self.points.last().unwrap().0;
        let (a, b) = (first.min(last), first.max(last));
        points.retain(|p| p.0 < a || p.0 > b);
        if a >= guard && !points.iter().any(|p| (a - guard..a).contains(&p.0)) {
            points.push((a - guard, eval(a - guard)));
        }
        if b + guard <= end && !points.iter().any(|p| p.0 > b && p.0 <= b + guard) {
            points.push((b + guard, eval(b + guard)));
        }
        points.extend(self.ordered());
        points.sort_unstable_by_key(|p| p.0);
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, Stroke, json};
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
}
