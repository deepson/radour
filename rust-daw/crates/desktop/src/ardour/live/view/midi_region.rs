// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-03/06/08, ROLL-01. The editor owns only the uncommitted gesture.
//! Positions on the wire are session samples. Ardour owns beat rounding,
//! region and source identity, layered playback and reversible changes.
use super::*;
use daw_control::engine::Clip;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Move(&'static str),
    Left,
    Right,
}
#[derive(Clone)]
pub(super) struct Preview {
    id: String,
    track: String,
    start: i64,
    end: i64,
    // Source anchors are deliberately independent of the visible bounds.
    // Trimming clips notes, it doesn't stretch them.
    origin: i64,
    copy: bool,
}
impl Preview {
    fn original(c: &Clip) -> Self {
        Self {
            id: c.id.clone(),
            track: c.track.clone(),
            start: c.frame,
            end: c.end_frame,
            origin: c.frame,
            copy: false,
        }
    }
    pub(super) fn accept(self, v: &mut Live, s: &State) {
        if v.edit.region_id() != Some(&self.id) {
            return;
        }
        let Some(old) = v.state.as_ref() else { return };
        if s.snap.version.revision == old.snap.version.revision {
            return;
        }
        let selected = if self.copy {
            let ids: HashSet<_> = old.music.clips.iter().map(|c| &c.id).collect();
            s.music
                .clips
                .iter()
                .find(|c| c.track == self.track && !ids.contains(&c.id))
        } else {
            s.music.clips.iter().find(|c| c.id == self.id)
        };
        if let Some(c) = selected {
            v.selected = c.track.clone();
            v.edit.select_inside(&c.id);
        }
    }
}
pub(super) struct Drag {
    pub(super) at: Point<Pixels>,
    anchor: Point<Pixels>,
    kind: Kind,
    scale: Scale,
    revision: u64,
    bypass: bool,
    previous: (String, edit::Editor),
    source: Preview,
    first: i64,
    preview: Option<Preview>,
}
impl Drag {
    pub(super) fn vertical(&self) -> bool {
        matches!(self.kind, Kind::Move(_))
    }
    pub(super) fn cancel(self, v: &mut Live) {
        (v.selected, v.edit) = self.previous;
        v.camera.scroll(self.scale.start);
    }
    pub(super) fn drag(&mut self, v: &mut Live, p: Point<Pixels>, finish: bool) {
        self.at = p;
        self.preview = None;
        let Some(s) = v.state.as_ref() else { return };
        if s.snap.version.revision != self.revision || !s.snap.session.transport.stopped {
            return;
        }
        if (p.x - self.anchor.x).abs() < px(2.)
            && (p.y - self.anchor.y).abs() < px(2.)
            && self.scale.start == v.camera.start
        {
            if finish {
                v.selection_checkpoint(self.previous.clone())
            }
            return;
        }
        let scale = Scale {
            start: v.camera.start,
            ..self.scale
        };
        let delta = scale.time(p.x) - self.scale.time(self.anchor.x);
        let src = &self.source;
        let limit = s.snap.session.end;
        let mut next = src.clone();
        let base = if self.kind == Kind::Right {
            src.end
        } else {
            src.start
        };
        let desired = base + delta;
        let at = if delta == 0 {
            base
        } else {
            v.views
                .current
                .timing
                .magnet(s, self.bypass, &v.anchors)
                .map_or(desired, |m| m.snap(desired, scale))
        };
        let command = match self.kind {
            Kind::Left | Kind::Right => {
                let left = self.kind == Kind::Left;
                let edge = if left { "left" } else { "right" };
                let at = if left {
                    at.clamp(self.first, src.end - 1)
                } else {
                    at.clamp(src.start + 1, limit.max(src.end))
                };
                if at == base {
                    return;
                }
                if left {
                    next.start = at
                } else {
                    next.end = at
                }
                json!({"op":"music.trim","clip":src.id,"edge":edge,"at":at})
            }
            Kind::Move(mode) => {
                let bounds = v.scroll.viewport_bounds();
                if finish && (p.y < bounds.top() || p.y >= bounds.bottom()) {
                    v.status = crate::tr("Перенос отменён").into();
                    return;
                }
                let y =
                    p.y.clamp(bounds.top(), (bounds.bottom() - px(1.)).max(bounds.top()));
                let dst = v
                    .lane_ids(s)
                    .into_iter()
                    .enumerate()
                    .find(|(i, _)| {
                        v.scroll
                            .bounds_for_item(*i)
                            .is_some_and(|b| b.top() <= y && y < b.bottom())
                    })
                    .map(|(_, id)| id);
                let Some(id) =
                    dst.filter(|id| s.music.console.iter().any(|r| r.id == *id && r.midi_track))
                else {
                    v.status = crate::tr("Перетащите область на MIDI-дорожку").into();
                    return;
                };
                let len = src.end - src.start;
                let at = if v.views.current.lock_time {
                    src.start
                } else {
                    at.clamp(0, (limit - len).max(0))
                };
                if at == src.start && id == src.track {
                    return;
                }
                next.track = id;
                next.start = at;
                next.end = at + len;
                next.origin = at;
                next.copy = mode != "move";
                json!({"op":"music.transfer","clip":src.id,"track":next.track,"at":at,"mode":mode})
            }
        };
        if finish {
            v.selection_checkpoint(self.previous.clone());
            v.send(Action::Music(command));
            if v.waiting {
                v.pending_midi = Some(next)
            }
        } else {
            self.preview = Some(next);
        }
    }
}
fn grip_width(width: f32, dpi: f32) -> f32 {
    (width * 0.25).min((10. / dpi).max(7.))
}
#[derive(Clone, Copy)]
struct Target {
    scale: Scale,
    index: usize,
    height: f32,
}
impl Target {
    fn down(&self, v: &mut Live, e: &MouseDownEvent) {
        let Some(s) = v.state.as_ref() else { return };
        let Some(c) = s.music.clips.get(self.index) else {
            return;
        };
        let scale = self.scale;
        let point = v.snap_pointer(scale, e.position.x, e.modifiers.alt);
        let copy = e.modifiers.control || e.modifiers.platform;
        let x = f32::from(e.position.x) - scale.left;
        let a = scale.x(c.frame);
        let b = scale.x(c.end_frame);
        let width = grip_width(b - a, scale.dpi);
        let kind = if !copy && (x - a).min(b - x) < width {
            if x - a < b - x {
                Kind::Left
            } else {
                Kind::Right
            }
        } else if !copy {
            Kind::Move("move")
        } else if e.modifiers.shift {
            Kind::Move("link")
        } else {
            Kind::Move("fork")
        };
        let left = e.button == MouseButton::Left;
        if !left
            && v.selected_lane(&c.track)
            && v.edit.spans().iter().any(|&(a, b)| a <= point && point < b)
        {
            v.activate_interval(point);
            v.selection_popup(e.position);
            return;
        }
        let second = left && e.click_count == 2 && !copy && v.edit.region_id() == Some(&c.id);
        let smart_range = v.edit.smart()
            && !copy
            && matches!(kind, Kind::Move(_))
            && v.lane_ids(s)
                .iter()
                .position(|id| *id == c.track)
                .and_then(|i| v.scroll.bounds_for_item(i))
                .is_some_and(|r| f32::from(e.position.y - r.top()) < (self.height + 17.) * 0.5);
        if left && (v.edit.ranging() || smart_range) && !second {
            let route = c.track.clone();
            let span = (c.id.clone(), c.frame, c.end_frame);
            v.start_range(&route, scale, e, None, Some(span));
            return;
        }
        let previous = (v.selected.clone(), v.edit.clone());
        v.edit.clear();
        v.edit.select_inside(&c.id);
        v.selected = c.track.clone();
        if !left {
            v.selection_checkpoint(previous);
            v.midi_menu(e.position, point);
            return;
        }
        if v.edit.cutting() {
            v.midi_action(Command::Split, point);
            return;
        }
        if second {
            v.roll.choose(self.index, c);
            v.show(Page::Piano);
            return;
        }
        // In draw mode a single click selects this region. Changing page on
        // the first press would turn the second press into an unwanted note.
        if v.edit.drawing()
            || c.position_locked
            || c.locked
            || !s.snap.session.transport.stopped
            || v.waiting
        {
            v.selection_checkpoint(previous);
            return;
        }
        let source = Preview::original(c);
        let first = (c.frame.max(0)
            - ((c.end_frame - c.frame) as f64 * c.offset as f64 / c.length.max(1) as f64).round()
                as i64)
            .clamp(0, c.frame.max(0));
        v.gesture = Some(Gesture::MidiClip(Box::new(Drag {
            at: e.position,
            anchor: e.position,
            kind,
            scale,
            revision: s.snap.version.revision,
            bypass: e.modifiers.alt,
            previous,
            source,
            first,
            preview: None,
        })));
    }
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    Roll,
    Rename,
    Split,
    Duplicate,
    Link,
    Mute,
    Lock,
    Opacity,
    Delete,
    Left,
    Right,
    Nudge(i64),
}
impl Live {
    pub(super) fn active_midi(&self) -> Option<&Clip> {
        let id = self.edit.region_id()?;
        self.state.as_ref()?.music.clips.iter().find(|c| c.id == id)
    }
    pub(super) fn midi_action(&mut self, cmd: Command, at: i64) {
        let Some(s) = self.state.as_ref() else { return };
        let Some(id) = self.edit.region_id() else {
            return;
        };
        let Some((index, c)) = s.music.clips.iter().enumerate().find(|(_, c)| c.id == id) else {
            return;
        };
        use Command::*;
        let edit = match cmd {
            Roll => {
                self.roll.choose(index, c);
                self.show(Page::Piano);
                return;
            }
            Rename => {
                self.rename_region();
                return;
            }
            Split if at <= c.frame || at >= c.end_frame => {
                self.status = crate::tr("Поместите точку разреза внутрь MIDI-области").into();
                return;
            }
            Split => json!({"op":"music.split","clip":id,"at":at}),
            Delete => json!({"op":"music.delete","clip":id}),
            Mute => json!({"op":"music.flag","clip":id,"flag":"muted","enabled":!c.muted}),
            Opacity => json!({"op":"music.flag","clip":id,"flag":"opaque","enabled":!c.opaque}),
            Lock => {
                json!({"op":"music.flag","clip":id,"flag":"position_locked","enabled":!c.position_locked})
            }
            Left | Right => {
                json!({"op":"music.trim","clip":id,"edge":if matches!(cmd,Left){"left"}else{"right"},"at":at})
            }
            Nudge(n) => {
                let step = i64::from(self.views.current.timing.nudge_samples(s.model.rate));
                json!({"op":"music.transfer","clip":id,"track":c.track,"at":(c.frame+n*step).max(0),"mode":"move"})
            }
            Duplicate | Link => {
                let mut next = Preview::original(c);
                next.start = c.end_frame;
                next.end += c.end_frame - c.frame;
                next.origin = next.start;
                next.copy = true;
                let command = json!({"op":"music.transfer","clip":id,"track":c.track,"at":next.start,
                    "mode":if matches!(cmd,Link){"link"}else{"fork"}});
                self.send(Action::Music(command));
                if self.waiting {
                    self.pending_midi = Some(next)
                }
                return;
            }
        };
        self.send(Action::Music(edit))
    }
    pub(super) fn midi_shortcut(&mut self, k: &Keystroke) -> bool {
        if !matches!(self.views.current.page, Page::Editor | Page::Split)
            || self.gesture.is_some()
            || self.menu.is_some()
            || self.active_midi().is_none()
            || self.edit.range.is_some()
        {
            return false;
        }
        let main = k.modifiers.control || k.modifiers.platform;
        use Command::*;
        let cmd = match (main, k.modifiers.alt, k.modifiers.shift, k.key.as_str()) {
            (true, false, false, "d" | "в") => Duplicate,
            (true, false, true, "d" | "в") => Link,
            (false, true, false, "9") => Rename,
            (false, false, false, "s" | "ы") => Split,
            (false, false, false, "m" | "ь") => Mute,
            (false, false, false, "delete" | "backspace") => Delete,
            (false, false, false, "j" | "о") => Left,
            (false, false, false, "k" | "л") => Right,
            (false, false, false, "," | "comma" | "б") => Nudge(-1),
            (false, false, false, "." | "period" | "ю") => Nudge(1),
            _ => return false,
        };
        self.midi_action(cmd, self.state.as_ref().map_or(0, |s| self.edit_point(s)));
        true
    }
}
impl Live {
    pub(super) fn midi_lane(
        &self,
        mut lane: Div,
        track: &str,
        scale: Scale,
        height: f32,
        pitch: midi_capture::Pitch,
        cx: &Context<Self>,
    ) -> Div {
        let Some(s) = self.state.as_ref() else {
            return lane;
        };
        let Some(t) = s.music.console.iter().find(|r| r.id == track) else {
            return lane;
        };
        let color = Self::route_tint(s, t);
        let preview = if let Some(Gesture::MidiClip(d)) = &self.gesture {
            d.preview.as_ref()
        } else {
            self.pending_midi.as_ref()
        };
        let mut visible = Vec::new();
        for (index, c) in s.music.clips.iter().enumerate() {
            let change = preview.filter(|v| v.id == c.id);
            if c.track == track && change.is_none_or(|v| v.copy) {
                visible.push((index, c, c.frame, c.end_frame, c.frame, false))
            }
            if let Some(v) = change.filter(|v| v.track == track) {
                visible.push((index, c, v.start, v.end, v.origin, true))
            }
        }
        visible.sort_by_key(|(_, c, _, _, _, drag)| (*drag, c.layer));
        for (index, c, start, end, origin, drag) in visible {
            let a = scale.x(start);
            let b = scale.x(end);
            if b <= 0. || a >= scale.width {
                continue;
            }
            let x = a.max(0.);
            let width = (b.min(scale.width) - x).max(1.);
            let on = drag || (self.edit.selected(&c.id) && preview.is_none());
            let bg = if on {
                0x782e30
            } else if c.muted {
                0x373638
            } else {
                tint(color, 0x202126, 36)
            };
            let border = if on {
                RED
            } else if c.muted {
                MUTED
            } else {
                color
            };
            let caption = if c.region_name.is_empty() {
                &c.name
            } else {
                &c.region_name
            };
            let header = midi_capture::header(height);
            let mut body = div()
                .absolute()
                .left(px(x))
                .top_0()
                .bottom_0()
                .w(px(width))
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(border))
                .overflow_hidden()
                .cursor_pointer();
            if header > 0. {
                body = body.child(
                    label(
                        format!(
                            " ♫ {}{}{}",
                            if c.position_locked { "▣ " } else { "" },
                            if c.muted { "× " } else { "" },
                            caption
                        ),
                        if c.muted { MUTED } else { INK },
                    )
                    .text_size(px(11.))
                    .h(px(header))
                    .truncate(),
                );
            }
            let target = Target {
                scale,
                index,
                height,
            };
            for button in [MouseButton::Left, MouseButton::Right] {
                body = body.on_mouse_down(
                    button,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        target.down(v, e);
                        cx.notify();
                    }),
                );
            }
            let base = scale.x(origin);
            let unit = (c.end_frame - c.frame) as f64 / c.length.max(1) as f64 * scale.width as f64
                / scale.span as f64;
            let mut notes = Vec::new();
            for (i, n) in c.notes.iter().enumerate() {
                let (left, right) = if let Some([a, b]) = c.note_frames.get(i) {
                    (
                        scale.x(origin + *a - c.frame),
                        scale.x(origin + *b - c.frame),
                    )
                } else {
                    let left = base + (n[0] as f64 * unit) as f32;
                    (left, left + (n[2] as f64 * unit) as f32)
                };
                if left >= x + width {
                    break;
                }
                let right = right.max(left + 1. / scale.dpi).min(x + width);
                let left = left.max(x);
                if right <= left {
                    continue;
                }
                let ink = if c.muted {
                    MUTED
                } else {
                    tint(0xffedcd, 0xb69b77, (n[3].clamp(0, 127) * 100 / 127) as u32)
                };
                notes.push((left - x, right - left, n[1] as u8, ink));
            }
            body = body.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let h = f32::from(bounds.size.height);
                        for (u, width, key, ink) in notes {
                            let (y, sy) = pitch.y(key, h);
                            w.paint_quad(fill(
                                Bounds::new(
                                    bounds.origin + point(px(u), px(y)),
                                    size(px(width), px(sy.max(1. / scale.dpi))),
                                ),
                                rgb(ink),
                            ));
                        }
                    },
                )
                .absolute()
                .left_0()
                .right_0()
                .top(px(header))
                .bottom_0(),
            );
            if !c.locked
                && !c.position_locked
                && !self.edit.ranging()
                && !self.edit.cutting()
                && !self.edit.drawing()
            {
                let grip = grip_width(b - a, scale.dpi);
                for (at, w) in [(a, grip), (b - grip, grip)] {
                    let lo = at.max(x);
                    let hi = (at + w).min(x + width);
                    if hi > lo {
                        body = body.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(lo - x))
                                .w(px(hi - lo))
                                .cursor_col_resize()
                                .hover(|b| b.bg(rgba(0xffffff21))),
                        );
                    }
                }
            }
            lane = lane.child(body);
        }
        lane
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn small_regions_keep_a_body_between_the_edges() {
        for width in [1., 4., 11., 17., 44., 100.] {
            let edge = super::grip_width(width, 2.);
            assert!(edge > 0. && 2. * edge <= 0.5 * width);
        }
    }
}
