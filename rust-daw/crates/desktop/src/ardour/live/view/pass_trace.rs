// SPDX-License-Identifier: GPL-3.0-or-later
//! AUTO-03. A monitor trace from already-published control samples.
//! Never send this decimated view to the session, renderer or undo stack.
use super::*;
use daw_control::engine::{FaderPass, Transport};
use std::collections::{BTreeMap, VecDeque};

const LIMIT: usize = 2048;
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dot {
    frame: i64,
    value: f64,
    start: bool,
}

#[derive(Default)]
struct Line {
    data: VecDeque<Dot>,
    active: bool,
}
impl Line {
    fn push(&mut self, frame: i64, value: f64, writing: bool) {
        if !writing || !value.is_finite() {
            self.active = false;
            return;
        }
        let value = value.clamp(0., 1.);
        if let Some(last) = self.data.back_mut() {
            if frame < last.frame {
                self.data.clear();
                self.active = false;
            } else if frame == last.frame {
                last.value = value;
                self.active = true;
                return;
            } else if self.active
                && !last.start
                && last.value == value
                && self.data[self.data.len() - 2].value == value
            {
                self.data.back_mut().unwrap().frame = frame;
                return;
            }
        }
        if self.data.len() >= LIMIT {
            self.data.pop_front();
            self.data.front_mut().unwrap().start = true;
        }
        self.data.push_back(Dot {
            frame,
            value,
            start: !self.active,
        });
        self.active = true;
    }
}

#[derive(Default)]
pub(super) struct Trails {
    pass: Option<(String, String, i64)>,
    lines: BTreeMap<u32, Line>,
}
impl Trails {
    pub fn count(&self) -> usize {
        self.lines.values().map(|l| l.data.len()).sum()
    }
    pub fn update(&mut self, t: &Transport, s: Option<&State>) {
        let Some(p) = t.fader_pass() else {
            self.clear();
            return;
        };
        let fader = if p.slot.is_none() {
            s.and_then(|s| s.music.console.iter().find(|r| r.id == p.track))
                .and_then(|r| {
                    r.slots
                        .iter()
                        .find(|slot| slot.kind == "fader")
                        .map(|slot| (&slot.id, r.max))
                })
        } else {
            None
        };
        let Some(slot) = p.slot.as_ref().or_else(|| fader.map(|f| f.0)) else {
            self.clear();
            return;
        };
        if !self
            .pass
            .as_ref()
            .is_some_and(|(r, s, a)| r == &p.track && s == slot && *a == p.start)
        {
            self.lines.clear();
            self.pass = Some((p.track.clone(), slot.clone(), p.start));
        }
        if let Some((_, max)) = fader
            && max > 0.
        {
            self.lines.entry(0).or_default().push(
                t.sample,
                clips::position(p.value * 2. / max),
                p.writing,
            );
        } else if p.index.is_some() {
            self.port(t.sample, p);
        }
        for q in &p.ports {
            self.port(t.sample, q);
        }
    }
    fn clear(&mut self) {
        if self.pass.take().is_some() {
            self.lines.clear();
        }
    }
    fn port(&mut self, frame: i64, p: &FaderPass) {
        if let (Some(i), Some(unit)) = (p.index, p.unit)
            && (p.writing || self.lines.contains_key(&i))
            && (self.lines.len() < 128 || self.lines.contains_key(&i))
        {
            self.lines
                .entry(i)
                .or_default()
                .push(frame, unit, p.writing);
        }
    }
    pub fn visible(&self, route: &str, key: &fx_lane::Endpoint, s: Scale) -> Option<Trace> {
        let (r, slot, _) = self.pass.as_ref()?;
        if route != r || &key.slot != slot {
            return None;
        }
        let dots = &self.lines.get(&key.index)?.data;
        let lo = dots
            .partition_point(|d| d.frame < s.start)
            .saturating_sub(1);
        let hi = (dots.partition_point(|d| d.frame <= s.start + s.span) + 1).min(dots.len());
        (hi > lo).then(|| Trace(dots.range(lo..hi).copied().collect()))
    }
}

pub(super) struct Trace(Vec<Dot>);
impl Trace {
    pub fn paint(&self, b: Bounds<Pixels>, w: &mut Window, s: Scale, step: bool) {
        let height = f32::from(b.size.height) + 1. / s.dpi;
        let pos = |x: f32, y: f32| b.origin + point(px(x), px(y));
        let mut path = PathBuilder::stroke(px(1.6));
        let mut drawn = false;
        for pair in self.0.windows(2) {
            let (a, d) = (pair[0], pair[1]);
            if d.start || d.frame <= s.start || a.frame >= s.start + s.span {
                continue;
            }
            // Interpolate in samples before converting to pixels. Never
            // submit path coordinates from far outside the viewport.
            let at = |frame: i64| {
                let frac = (frame - a.frame) as f64 / (d.frame - a.frame) as f64;
                let unit = if step {
                    a.value
                } else {
                    a.value + frac * (d.value - a.value)
                };
                pos(s.x(frame), fx_lane::y(unit, height))
            };
            path.move_to(at(a.frame.max(s.start)));
            path.line_to(at(d.frame.min(s.start + s.span)));
            if step && d.frame <= s.start + s.span {
                path.line_to(pos(s.x(d.frame), fx_lane::y(d.value, height)));
            }
            drawn = true;
        }
        if drawn && let Ok(p) = path.build() {
            w.paint_path(p, rgb(0xffb445));
        }
        for d in self.0.iter().filter(|d| d.start).chain(self.0.last()) {
            if (s.start..=s.start + s.span).contains(&d.frame) {
                let center = pos(s.x(d.frame) - 2., fx_lane::y(d.value, height) - 2.);
                w.paint_quad(fill(
                    Bounds::new(center, size(px(4.), px(4.))),
                    rgb(0xffb445),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dot, LIMIT, Line};
    #[test]
    fn touch_gaps_are_not_connected_and_latch_holds_are_compact() {
        let mut line = Line::default();
        for n in 0..5000 {
            line.push(n, 0.25, true);
        }
        assert_eq!(line.data.len(), 2);
        line.push(5000, 0., false);
        line.push(5001, 0.25, true);
        line.push(5002, 0.25, true);
        line.push(5003, 0.25, true);
        line.push(5003, 0.5, true);
        assert_eq!(line.data.len(), 4);
        assert!(line.data[2].start);
        assert_eq!(
            line.data[3],
            Dot {
                frame: 5003,
                value: 0.5,
                start: false
            }
        );
        line.push(1, 0.4, true);
        assert_eq!(line.data.len(), 1);
    }
    #[test]
    fn moving_trace_is_bounded_and_new_first_point_begins_a_stroke() {
        let mut line = Line::default();
        for i in 0..12000 {
            line.push(i, (i % 7) as f64 / 6., true);
        }
        assert_eq!(line.data.len(), LIMIT);
        assert!(line.data[0].start);
        assert_eq!(line.data[LIMIT - 1].frame, 11999);
    }
}
