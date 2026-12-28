// SPDX-License-Identifier: GPL-3.0-or-later
//! Transport actions: libardour owns timing, stop, loop transitions and return.
//! Bindings follow gtk2_ardour/ardour.keys.in at 22ed8656c2533e325322ff11831448e5123e0d4b.
use super::*;
use daw_control::engine::{Marker, Music};
use serde_json::json;

pub(super) fn special(m: &Music, mark: &Marker) -> Option<bool> {
    if m.cycle.as_ref().is_some_and(|l| l.id == mark.id) {
        Some(true)
    } else if m.punch_range.as_ref().is_some_and(|l| l.id == mark.id) {
        Some(false)
    } else {
        None
    }
}

fn extent(intervals: impl Iterator<Item = (i64, i64)>) -> Option<(i64, i64)> {
    intervals
        .filter(|(a, b)| b > a)
        .reduce(|(a, b), (x, y)| (a.min(x), b.max(y)))
}

impl Live {
    pub(super) fn session_edge(&mut self, end: bool) {
        let Some(s) = &self.state else { return };
        let session = &s.snap.session;
        self.send(Action::Seek(if end { session.end } else { session.start }));
    }
    pub(super) fn edit_extent(&self, s: &State) -> Option<(i64, i64)> {
        if self.edit.selection.timeline.is_some() {
            return self.edit.selection.timeline;
        }
        if self.edit.range.is_some() {
            return extent(self.edit.spans().into_iter());
        }
        let id = self.edit.region_id()?;
        let ids = self.edit.objects();
        if ids.len() == 1 {
            if let Some(c) = s.music.clips.iter().find(|c| c.id == id) {
                return Some((c.frame, c.end_frame));
            }
            let r = s.regions.iter().find(|r| r.id == id)?;
            return Some((r.start, r.start + r.length));
        }
        let ids = ids.into_iter().collect::<HashSet<_>>();
        extent(
            s.regions
                .iter()
                .filter(|r| ids.contains(&r.id))
                .map(|r| (r.start, r.start + r.length)),
        )
    }
    pub(super) fn set_transport_range(&mut self, cycle: bool, a: i64, b: i64) {
        if a >= b {
            self.status = crate::tr("Конец должен быть правее начала").into();
            return;
        }
        self.change(|p| p.timing.set("ranges", true));
        self.send(Action::Music(json!({"op":if cycle {"transport.set_loop"}else{"transport.set_punch"},"start":a,"end":b})));
    }
    pub(super) fn audition_range(&mut self, start: i64, end: i64) {
        self.send(Action::Control(
            json!({"op":"transport.play_range","start":start,"end":end}),
        ))
    }
    pub(super) fn transport_action(&mut self, name: &str) {
        let Some(s) = &self.state else { return };
        let t = &s.snap.session.transport;
        let analysis = t.analysis.as_ref();
        match name {
            "once" | "set_loop" | "set_punch" => {
                let Some((a, b)) = self.edit_extent(s) else {
                    self.status = crate::tr("Сначала выделите диапазон или регионы").into();
                    return;
                };
                if name == "once" {
                    self.audition_range(a, b)
                } else {
                    self.set_transport_range(name == "set_loop", a, b)
                }
            }
            "punch" | "in" | "out" => {
                let a = s.music.punch_in;
                let b = s.music.punch_out;
                let (start, end) = match name {
                    "in" => (!a, b),
                    "out" => (a, !b),
                    _ => (!(a && b), !(a && b)),
                };
                if (start || end) && s.music.punch_range.is_none() {
                    self.status =
                        crate::tr("Выделите диапазон и нажмите [ для задания границ врезки").into();
                    return;
                }
                self.send(Action::Music(
                    json!({"op":"transport.punch","in_enabled":start,"out_enabled":end}),
                ));
            }
            "auto_play" => self.send(Action::AutoPlay(!t.auto_play)),
            "from" => {
                let frame = self.edit_point(s);
                self.send(Action::Control(
                    json!({"op":"transport.play_from","frame":frame}),
                ));
            }
            "loop" => {
                if s.music.cycle.is_none() {
                    self.status =
                        crate::tr("Выделите фрагмент и нажмите ] для задания петли").into();
                    return;
                }
                let enabled = !analysis.is_some_and(|a| a.loop_play);
                if enabled {
                    self.change(|p| p.timing.set("ranges", true));
                }
                self.send(Action::Control(
                    json!({"op":"transport.loop","enabled":enabled}),
                ));
            }
            "return" => {
                let enabled = !analysis.is_some_and(|a| a.auto_return);
                self.send(Action::Music(
                    json!({"op":"transport.auto_return","enabled":enabled}),
                ));
            }
            "click" => {
                let enabled = !analysis.is_some_and(|a| a.click);
                self.send(Action::Control(
                    json!({"op":"transport.metronome","enabled":enabled}),
                ));
            }
            "panic" => {
                if self.keys.panel.visible {
                    self.keys.release_all(true);
                    self.keys.send(&self.tx);
                }
                self.send(Action::Control(json!({"op":"transport.panic"})))
            }
            "in_loop" | "in_punch" => {
                let l = if name == "in_loop" {
                    &s.music.cycle
                } else {
                    &s.music.punch_range
                };
                let Some(l) = l else {
                    self.status = crate::tr("Границы ещё не заданы").into();
                    return;
                };
                let tracks = self.audio_ids();
                let ids = s
                    .regions
                    .iter()
                    .filter(|r| {
                        r.start < l.end
                            && r.start + r.length > l.frame
                            && tracks.contains(&r.track_id)
                    })
                    .map(|r| r.id.clone())
                    .collect();
                if let Err(e) = self.select_objects(ids) {
                    self.status = e;
                }
            }
            _ => {}
        }
    }
    pub(super) fn transport_key(&mut self, k: &Keystroke) -> bool {
        if self.gesture.is_some() || self.menu.is_some() || self.floating.is_some() {
            return false;
        }
        if self.speed_key(k) {
            return true;
        }
        let m = k.modifiers;
        let main = m.control || m.platform;
        let editor = matches!(self.views.current.page, Page::Editor | Page::Split);
        let bracket = editor
            && (self.edit.selection.timeline.is_some()
                || self.edit.range.is_some()
                || !self.views.current.lab_keys && !self.edit.objects().is_empty());
        let action = match (main, m.alt, m.shift, k.key.as_str()) {
            (true, false, false, "space")
                if self.arming || self.state.as_ref().is_some_and(|s| s.punch.is_some()) =>
            {
                self.send(Action::AbortCapture);
                return true;
            }
            (false, false, true, "space") => {
                self.record();
                return true;
            }
            (false, false, true, "comma" | "," | "б") | (false, false, _, "<" | "less") => {
                self.capture_with_lead(false, Some(self.views.current.record_lead.key()));
                return true;
            }
            (false, false, true, "period" | "." | "ю") | (false, false, _, ">" | "greater") => {
                self.capture_with_lead(false, Some("count"));
                return true;
            }
            (false, true, true, "r" | "к") => {
                self.start_capture(true);
                return true;
            }
            (false, true, false, "space") => "once",
            (true, false, true, "space") => "from",
            (false, false, false, "l" | "д") => "loop",
            (false, false, false, "7") => "return",
            (true, false, false, "7") => "auto_play",
            (false, false, false, "8") => "punch",
            (false, false, false, "grave" | "`" | "ё") => "click",
            (false, false, false, "]" | "bracketright" | "ъ") if bracket => "set_loop",
            (false, false, false, "[" | "bracketleft" | "х") if bracket => "set_punch",
            (true, false, false, "l" | "д") if editor => "in_loop",
            (false, false, true, "d" | "в") if editor => "in_punch",
            _ => return false,
        };
        self.transport_action(action);
        true
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn selection_includes_gaps_and_keeps_extremes() {
        assert_eq!(
            super::extent([(500, 710), (120, 410), (630, 635), (100, 100)].into_iter()),
            Some((120, 710))
        );
        assert_eq!(super::extent([(0, 0)].into_iter()), None);
    }
}
