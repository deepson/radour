// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-02,04,05,06,07. Preview in clip ticks, commit one native note diff.
//! Reference for note grips and context actions:
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/pianoroll.cc
use super::*;
use std::collections::BTreeSet;

// Match the complete six-field row used by note_batch. A unison can have
// the same onset, pitch and channel yet differ in length or either velocity.
type Keys = BTreeSet<MusicNote>;
pub(super) const AMBIGUOUS: &str = "Выделенные ноты изменились или совпадают. Выберите их заново";
impl Roll {
    pub(super) fn set_notes(&mut self, notes: &[MusicNote]) {
        self.keys = notes.iter().copied().collect();
        self.selection = notes.first().copied();
        if let Some(n) = notes.first() {
            self.velocity = n[3];
            self.channel = n[4];
        }
    }
    pub(super) fn picked(&self, c: &Clip) -> Vec<MusicNote> {
        picked_rows(&c.notes, &self.keys, self.selection)
    }
}

pub(super) fn picked_rows(
    notes: &[MusicNote],
    keys: &Keys,
    lead: Option<MusicNote>,
) -> Vec<MusicNote> {
    if keys.is_empty() || keys.len() > notes.len() {
        return Vec::new();
    }
    let mut rows: Vec<_> = notes.iter().copied().filter(|n| keys.contains(n)).collect();
    // The host sorts by full row. An exact duplicate has no unambiguous
    // address, and a partial selection must never turn into a partial edit.
    if rows.len() != keys.len() || rows.windows(2).any(|p| p[0] == p[1]) {
        return Vec::new();
    }
    if let Some(i) = rows.iter().position(|&n| Some(n) == lead) {
        // The inspector keeps the other rows in clip order when the user
        // adds a third or subsequent note to the draft.
        rows[..=i].rotate_right(1);
    }
    rows
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Move,
    Start,
    End,
    Velocity,
    Ramp(i64),
    Box,
    Draw,
}

fn transform(notes: &[MusicNote], mode: Motion, dx: i64, dy: i64, end: i64) -> Vec<MusicNote> {
    if notes.is_empty() {
        return vec![];
    }
    let first = notes.iter().map(|n| n[0]).min().unwrap();
    let last = notes.iter().map(|n| n[0] + n[2]).max().unwrap();
    let duration = notes.iter().map(|n| n[2]).min().unwrap();
    let low = notes.iter().map(|n| n[1]).min().unwrap();
    let high = notes.iter().map(|n| n[1]).max().unwrap();
    let dx = match mode {
        Motion::Move => dx.clamp(-first, (end - last).max(0)),
        Motion::Start => dx.clamp(-first, duration - 1),
        Motion::End => dx.clamp(1 - duration, (end - last).max(0)),
        _ => 0,
    };
    notes
        .iter()
        .copied()
        .map(|mut n| {
            match mode {
                Motion::Move => {
                    n[0] += dx;
                    n[1] += dy.clamp(-low, 127 - high)
                }
                Motion::Start => {
                    n[0] += dx;
                    n[2] -= dx
                }
                Motion::End => n[2] += dx,
                Motion::Velocity => n[3] = (n[3] + dy).clamp(1, 127),
                _ => (),
            }
            n
        })
        .collect()
}

pub(super) fn velocity_ramp(notes: &[MusicNote], a: (i64, i64), b: (i64, i64)) -> Vec<MusicNote> {
    let ((start, first), (end, last)) = if a.0 <= b.0 { (a, b) } else { (b, a) };
    let span = end - start;
    notes
        .iter()
        .copied()
        .map(|mut n| {
            if (start..=end).contains(&n[0]) {
                n[3] = if span == 0 {
                    last
                } else {
                    ((end - n[0]) * first + (n[0] - start) * last + span / 2) / span
                }
                .clamp(1, 127);
            }
            n
        })
        .collect()
}

fn legato(before: &[MusicNote], all: &[MusicNote], trim_only: bool, end: i64) -> Vec<MusicNote> {
    // Finish chords together at the next distinct attack on each channel.
    // Overlap removal only shortens notes before the next *same* pitch.
    let starts: BTreeSet<_> = all
        .iter()
        .map(|n| (n[4], if trim_only { n[1] } else { -1 }, n[0]))
        .collect();
    before
        .iter()
        .copied()
        .map(|mut n| {
            let pitch = if trim_only { n[1] } else { -1 };
            if let Some(&(_, _, next)) = starts
                .range((n[4], pitch, n[0] + 1)..=(n[4], pitch, end))
                .next()
            {
                let duration = next - n[0];
                if !trim_only || duration < n[2] {
                    n[2] = duration;
                }
            }
            n
        })
        .collect()
}

fn marquee(notes: &[MusicNote], a: (i64, i64), b: (i64, i64), previous: &Keys) -> Vec<MusicNote> {
    notes
        .iter()
        .copied()
        .filter(|n| {
            previous.contains(n)
                || (a.1.min(b.1)..=a.1.max(b.1)).contains(&n[1])
                    && n[0] <= a.0.max(b.0)
                    && n[0] + n[2] > a.0.min(b.0)
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) struct GridPos {
    pub base: i64,
    pub scale: f32,
    pub h: f32,
}
impl GridPos {
    fn tick(self, x: Pixels) -> i64 {
        self.base + ((f32::from(x) - SIDE_BAR - KEY) / self.scale).floor() as i64
    }
    fn ramp_point(
        self,
        at: Point<Pixels>,
        bottom: i64,
        notes: &[MusicNote],
        step: i64,
    ) -> (i64, i64) {
        let page = self.base..self.base + step * 16;
        let tick = self.tick(at.x).clamp(page.start, page.end - 1);

        let closest = notes
            .iter()
            .map(|n| n[0])
            .filter(|t| page.contains(t))
            .min_by_key(|t| (t - tick).abs())
            .filter(|t| (self.left(*t) - f32::from(at.x)).abs() < 10.);
        let velocity = ((bottom as f32 - f32::from(at.y)) / VELOCITY_SCALE).round() as i64;
        (
            closest.unwrap_or(tick).max(self.base),
            velocity.clamp(1, 127),
        )
    }
    fn left(self, t: i64) -> f32 {
        SIDE_BAR + KEY + (t - self.base) as f32 * self.scale
    }
}

pub(crate) struct NoteDrag {
    clip: String,
    rev: u64,
    grid: GridPos,
    at: Point<Pixels>,
    anchor: (i64, i64),
    before: Vec<MusicNote>,
    after: Vec<MusicNote>,
    picked: Keys,
    mode: Motion,
    step: i64,
    copy: bool,
    was_selected: bool,
    moved: bool,
    cursor: Point<Pixels>,
}
impl NoteDrag {
    pub(super) fn ramp(&self) -> Option<((i64, i64), (i64, i64))> {
        let Motion::Ramp(bottom) = self.mode else {
            return None;
        };
        Some((
            self.anchor,
            self.grid
                .ramp_point(self.cursor, bottom, &self.before, self.step),
        ))
    }
    pub(super) fn lead(&self) -> Option<MusicNote> {
        self.after.first().copied()
    }
    pub(crate) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        let Some(s) = v.state.as_deref() else { return };
        let Some(c) = v.roll.clip(s) else { return };
        if c.id != self.clip || self.rev != s.snap.version.revision || !v.roll.enabled {
            v.status =
                crate::tr("Сессия изменилась во время жеста · ноты оставлены без изменений").into();
            self.after.clear();
            return;
        }
        let x = f32::from(at.x - self.at.x);
        let y = f32::from(self.at.y - at.y);
        self.cursor = at;
        self.moved |= x.abs() >= 3. || y.abs() >= 3.;
        let dy = (y / self.grid.h).round() as i64;
        let delta = if self.moved {
            (x / self.grid.scale / self.step as f32).round() as i64 * self.step
        } else {
            0
        };
        match self.mode {
            Motion::Ramp(bottom) => {
                let b = self.grid.ramp_point(at, bottom, &self.before, self.step);
                self.after = velocity_ramp(&self.before, self.anchor, b);
                if finish && self.moved && self.after != self.before {
                    v.commit_notes(self.clip.clone(), &self.before, &self.after, "change");
                }
                return;
            }
            Motion::Box => {
                self.after = if self.moved {
                    marquee(
                        &c.notes,
                        self.anchor,
                        (self.grid.tick(at.x), self.anchor.1 + dy),
                        &self.picked,
                    )
                } else {
                    self.before.clone()
                };
                self.after.retain(|n| v.roll.shown(n));
                if finish {
                    v.roll.set_notes(&self.after);
                }
                return;
            }
            Motion::Draw => {
                let mut n = self.before[0];
                if self.moved && x.abs() >= 3. {
                    let end = (self.grid.tick(at.x).div_euclid(self.step) + 1) * self.step;
                    n[2] = (end.min(c.length) - n[0]).max(1);
                }
                self.after = vec![n];
                if finish {
                    v.commit_notes(self.clip.clone(), &[], &self.after, "insert");
                }
                return;
            }
            _ => {}
        }
        if !self.moved {
            // As in Ardour NoteDrag::finished, defer a plain click on the
            // group until release. A drag must still move/copy every member.
            if finish && self.mode == Motion::Move {
                v.roll
                    .set_notes(click_selection(&self.before, self.copy, self.was_selected));
            }
            return;
        }
        self.after = transform(
            &self.before,
            self.mode,
            delta,
            if self.mode == Motion::Velocity {
                (y / VELOCITY_SCALE).round() as i64
            } else {
                dy
            },
            c.length,
        );
        if finish && self.after != self.before {
            v.commit_notes(
                self.clip.clone(),
                &self.before,
                &self.after,
                if self.copy { "copy" } else { "change" },
            );
        }
    }
}
impl Live {
    pub(super) fn note_editable(&self, c: &Clip) -> bool {
        !c.locked
            && !self.arming
            && !self.waiting
            && !self.offline
            && self.state.as_ref().is_some_and(|s| {
                s.snap.session.transport.stopped && s.punch.is_none() && s.midi_take.is_none()
            })
    }
    pub(crate) fn note_available(&self, j: usize) -> bool {
        self.roll.enabled
            && self
                .state
                .as_deref()
                .and_then(|s| self.roll.clip(s))
                .is_some_and(|c| {
                    if j == 14 {
                        !c.notes.is_empty()
                    } else {
                        self.roll.visible(c).is_some()
                            && self.note_editable(c)
                            && self.roll.keys.len() <= 1024
                    }
                })
    }
    pub(super) fn commit_notes(
        &mut self,
        clip: String,
        from: &[MusicNote],
        to: &[MusicNote],
        mode: &str,
    ) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        if c.id != clip
            || !self.note_editable(c)
            || (from.is_empty() && mode != "insert")
            || from.len() > 1024
        {
            self.status =
                crate::tr("Правка до 1024 нот · остановите транспорт и снимите блокировку").into();
            return;
        }
        if from == to {
            return;
        }
        if to.iter().any(|n| n[0] < 0 || n[0] + n[2] > c.length) {
            self.status = crate::tr("Ноты выходят за границу MIDI-региона").into();
            return;
        }
        if conflicts(&c.notes, from, to, mode == "copy") {
            self.status =
                crate::tr("Перекрытие нот одной высоты и канала · правка отменена").into();
            return;
        }
        let mut args = json!({"op":"music.notes","clip":clip,"mode":mode,"before":from,"after":to});
        if let Some(zone) = self.roll.channels.zone {
            if mode == "voicing" {
                self.status =
                    crate::tr("Для смены аккорда на одном канале выключите перенос MPE").into();
                return;
            }
            args["op"] = json!("music.mpe");
            args["zone"] = json!(zone);
        } else if mode == "insert"
            && let [n] = to
        {
            // Keep the original one-note command on hosts without batch insert.
            args = json!({"op":"music.add","clip":clip,"tick":n[0],"key":n[1],"length":n[2],"velocity":n[3],"channel":n[4]});
        }
        self.roll
            .expect_notes(s, c, if mode == "copy" { &[] } else { from }, Some(to));
        self.send(Action::Music(args));
    }
    pub(crate) fn note_action(&mut self, j: usize) {
        let Some(c) = self.state.as_deref().and_then(|s| self.roll.clip(s)) else {
            return;
        };
        if j == 14 {
            let notes: Vec<_> = c
                .notes
                .iter()
                .copied()
                .filter(|n| self.roll.shown(n))
                .collect();
            self.roll.set_notes(&notes);
            return;
        }
        let ns = self.roll.picked(c);
        if ns.is_empty() {
            if !self.roll.keys.is_empty() {
                self.status = AMBIGUOUS.into();
            }
            return;
        }
        let step = self.roll.step;
        let mut mode = "change";
        let out = match j {
            0 | 1 => transform(
                &ns,
                Motion::Move,
                if j == 0 { -step } else { step },
                0,
                c.length,
            ),
            2 | 3 | 10 | 11 => transform(
                &ns,
                Motion::Move,
                0,
                match j {
                    2 => -1,
                    3 => 1,
                    10 => -12,
                    _ => 12,
                },
                c.length,
            ),
            4 | 5 => transform(
                &ns,
                Motion::End,
                if j == 4 { -step / 4 } else { step / 4 },
                0,
                c.length,
            ),
            6 | 7 => transform(
                &ns,
                Motion::Velocity,
                0,
                if j == 6 { -5 } else { 5 },
                c.length,
            ),
            8 => {
                self.quantize();
                return;
            }
            9 => {
                mode = "remove";
                vec![]
            }
            12 | 13 => legato(&ns, &c.notes, j == 13, c.length),
            15 => {
                mode = "copy";
                let span = ns.iter().map(|n| n[0] + n[2]).max().unwrap()
                    - ns.iter().map(|n| n[0]).min().unwrap();
                let delta = (span + step - 1) / step * step;
                ns.iter()
                    .copied()
                    .map(|mut n| {
                        n[0] += delta;
                        n
                    })
                    .collect()
            }
            _ => return,
        };
        self.commit_notes(c.id.clone(), &ns, &out, mode);
    }
    pub(crate) fn note_shortcut(&mut self, k: &Keystroke) -> bool {
        if !self.roll.enabled || self.menu.is_some() {
            return false;
        }
        if self.roll.source.is_some() {
            return self.source_key(k);
        }
        if self.roll.tuning.is_some() {
            return self.tuning_key(k);
        }
        if self.roll.seq.open {
            return self.sequence_key(k);
        }
        if self.roll.channels.open && k.key == "escape" {
            self.roll.channels.open = false;
            return true;
        }
        if self.list_key(k) || self.event_editor_key(k) {
            return true;
        }
        if matches!(self.gesture, Some(Gesture::Note(_))) {
            if k.key == "escape" {
                self.cancel_drag();
            }
            return k.key != "space";
        }
        if self.gesture.is_some() || k.modifiers.alt {
            return false;
        }
        let j = match (
            k.modifiers.control || k.modifiers.platform,
            k.modifiers.shift,
            k.key.as_str(),
        ) {
            (true, false, "a" | "ф") => 14,
            (true, false, "d" | "в") => 15,
            (false, false, "left") => 0,
            (false, false, "right") => 1,
            (false, false, "down") => 2,
            (false, false, "up") => 3,
            (false, true, "left") => 4,
            (false, true, "right") => 5,
            (false, true, "down") => 10,
            (false, true, "up") => 11,
            (false, false, "q" | "й") => 8,
            (false, false, "delete" | "backspace") => 9,
            (false, false, "escape") if !self.roll.keys.is_empty() => {
                self.roll.set_notes(&[]);
                return true;
            }
            _ => return false,
        };
        if self.note_available(j) {
            self.note_action(j)
        } else {
            self.status = crate::tr("Выберите ноты при остановленном транспорте").into()
        }
        true
    }
    pub(crate) fn piano_info(&self) -> Value {
        let Some(s) = self.state.as_deref() else {
            return Value::Null;
        };
        let Some(c) = self.roll.clip(s) else {
            return Value::Null;
        };
        let drag = self.piano_drag(c);
        json!({"clip":c.id,"notes":self.roll.picked(c),"step":self.roll.step,"step_entry":self.roll.step_status(),"sequence":self.roll.seq.status(),"tuning":self.roll.tuning,"source":self.roll.source,"page":self.roll.page,"bottom":self.roll.bottom,
            "fit_notes":self.roll.fit_notes,"pitch_range":self.roll.pitch_range(c),"note_mode":c.note_mode,
            "mpe":self.roll.channels.zone,"solo_channel":self.roll.channels.solo,"channel_colors":self.roll.channels.color,
            "lanes":self.roll.lanes.info(),"midnam":self.roll.lanes.names_status(),"channel":if drums(c){9}else{self.roll.channel},
            "tools":self.roll.tools,"preview":drag.map(|d|&d.after),"copy":drag.is_some_and(|d|d.copy)})
    }
    pub(super) fn piano_drag(&self, c: &Clip) -> Option<&NoteDrag> {
        match &self.gesture {
            Some(Gesture::Note(d))
                if d.clip == c.id
                    && self.state.as_ref().map(|s| s.snap.version.revision) == Some(d.rev) =>
            {
                Some(d)
            }
            _ => None,
        }
    }
    pub(super) fn note_menu(&mut self, n: Option<MusicNote>, at: Point<Pixels>) {
        if let Some(n) = n
            && !self.roll.keys.contains(&n)
        {
            self.roll.set_notes(&[n]);
        }
        self.menus.begin(true, at);
        self.menu = Some(22);
        self.menu_at = at;
        self.menu_sample = None;
    }
    pub(super) fn start_ramp(&mut self, at: Point<Pixels>, grid: GridPos, bottom: Pixels) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let before = self.roll.picked(c);
        if !self.note_editable(c) || before.is_empty() || before.len() > 1024 {
            self.status =
                crate::tr("Для линии Velocity выделите до 1024 нот и остановите транспорт").into();
            return;
        }
        let bottom = f32::from(bottom).round() as i64;
        let anchor = grid.ramp_point(at, bottom, &before, self.roll.step);
        self.gesture = Some(Gesture::Note(Box::new(NoteDrag {
            clip: c.id.clone(),
            rev: s.snap.version.revision,
            grid,
            at,
            cursor: at,
            anchor,
            mode: Motion::Ramp(bottom),
            step: self.roll.step,
            copy: false,
            was_selected: false,
            moved: false,
            picked: self.roll.keys.clone(),
            after: before.clone(),
            before,
        })));
    }
    pub(super) fn start_note(
        &mut self,
        e: &MouseDownEvent,
        n: Option<MusicNote>,
        key: i64,
        grid: GridPos,
        velocity: bool,
    ) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let tick = grid.tick(e.position.x);
        let ctrl = e.modifiers.control || e.modifiers.platform;
        let step = if e.modifiers.alt { 1 } else { self.roll.step };
        let was_selected = n.is_some_and(|row| self.roll.keys.contains(&row));
        let (mode, before) = if let Some(row) = n {
            if e.modifiers.shift {
                let mut notes = self.roll.picked(c);
                if was_selected {
                    notes.retain(|n| *n != row)
                } else {
                    notes.insert(0, row)
                }
                self.roll.set_notes(&notes);
                return;
            }
            let x = f32::from(e.position.x) - grid.left(row[0]);
            let mode = if velocity {
                Motion::Velocity
            } else if c.note_mode == "percussive" {
                Motion::Move
            } else {
                hit_note(x, note_width(row[2], grid.scale))
            };
            if was_selected {
                self.roll.selection = Some(row);
            } else if ctrl && mode == Motion::Move {
                let mut notes = self.roll.picked(c);
                notes.insert(0, row);
                self.roll.set_notes(&notes);
            } else {
                self.roll.set_notes(&[row]);
            }
            (mode, self.roll.picked(c))
        } else if e.modifiers.shift || ctrl {
            let from = if ctrl { self.roll.picked(c) } else { vec![] };
            (Motion::Box, from)
        } else {
            if tick < 0 || tick >= c.length {
                return;
            }
            let start = tick / step * step;
            let len = (self.roll.step * 4 / 5).min(c.length - start);

            (
                Motion::Draw,
                vec![[start, key, len, self.roll.velocity, self.roll.channel, 64]],
            )
        };
        if mode != Motion::Box && before.is_empty() {
            self.status = AMBIGUOUS.into();
            return;
        }
        if mode != Motion::Box && (!self.note_editable(c) || before.len() > 1024) {
            self.status =
                crate::tr("Правка до 1024 нот · остановите транспорт и снимите блокировку").into();
            return;
        }
        let picked = before.iter().copied().collect();
        self.gesture = Some(Gesture::Note(Box::new(NoteDrag {
            clip: c.id.clone(),
            rev: s.snap.version.revision,
            grid,
            at: e.position,
            cursor: e.position,
            anchor: (tick, key),
            mode,
            step,
            copy: ctrl && mode == Motion::Move,
            was_selected,
            moved: false,
            picked,
            after: before.clone(),
            before,
        })));
    }
    pub(super) fn note_preview<'a>(
        &'a self,
        c: &'a Clip,
    ) -> (
        std::borrow::Cow<'a, [MusicNote]>,
        std::borrow::Cow<'a, Keys>,
    ) {
        use std::borrow::Cow;
        let Some(d) = self.piano_drag(c) else {
            return (Cow::Borrowed(&c.notes), Cow::Borrowed(&self.roll.keys));
        };
        let keys = Cow::Owned(d.after.iter().copied().collect());
        if d.mode == Motion::Box || d.mode != Motion::Draw && (!d.moved || d.after == d.before) {
            return (Cow::Borrowed(&c.notes), keys);
        }
        if matches!(d.mode, Motion::Velocity | Motion::Ramp(_)) {
            // Keep each bar in its chord slot while previewing the drag.
            let preview: std::collections::BTreeMap<_, _> = d
                .before
                .iter()
                .copied()
                .zip(d.after.iter().copied())
                .collect();
            let notes = c
                .notes
                .iter()
                .map(|n| *preview.get(n).unwrap_or(n))
                .collect();
            return (Cow::Owned(notes), keys);
        }
        let notes = c
            .notes
            .iter()
            .copied()
            .filter(|n| d.copy || d.mode == Motion::Draw || !d.picked.contains(n))
            .chain(d.after.iter().copied())
            .collect();
        (Cow::Owned(notes), keys)
    }
    pub(super) fn note_rectangle(&self, c: &Clip, key: i64) -> Option<Div> {
        let d = self.piano_drag(c)?;
        if d.mode != Motion::Box || !d.moved {
            return None;
        }
        let a = d.anchor.1;
        let b = a + (f32::from(d.at.y - d.cursor.y) / d.grid.h).round() as i64;
        if !(a.min(b)..=a.max(b)).contains(&key) {
            return None;
        }
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(f32::from(d.at.x.min(d.cursor.x)) - SIDE_BAR - KEY))
                .w(px(f32::from(d.at.x - d.cursor.x).abs().max(1.)))
                .bg(rgba(0x60b5e63c))
                .border_l_1()
                .border_r_1()
                .border_color(rgb(CYAN)),
        )
    }
}
pub(super) fn grip(width: f32) -> f32 {
    (width * 0.25).min(7.)
}

// Hit-test the actual painted rectangle, including its minimum width. A
// one-tick note can be shorter than a pixel and still needs a move handle.
pub(super) fn note_width(duration: i64, scale: f32) -> f32 {
    (scale * duration as f32 - 1.).max(3.)
}

fn hit_note(x: f32, width: f32) -> Motion {
    let edge = grip(width);
    if x <= edge {
        Motion::Start
    } else if x >= width - edge {
        Motion::End
    } else {
        Motion::Move
    }
}

fn click_selection(notes: &[MusicNote], ctrl: bool, was_selected: bool) -> &[MusicNote] {
    // The first row is the note under the pointer. Ctrl already added it on
    // mouse-down if it wasn't part of the original selection.
    match (notes.split_first(), ctrl, was_selected) {
        (Some((first, _)), false, _) => std::slice::from_ref(first),
        (Some((_, rest)), true, true) => rest,
        _ => notes,
    }
}

fn conflicts(all: &[MusicNote], before: &[MusicNote], after: &[MusicNote], copy: bool) -> bool {
    if after.is_empty() {
        return false;
    }
    let remove: BTreeSet<_> = before.iter().copied().collect();
    let mut lane: Vec<_> = all
        .iter()
        .filter(|n| copy || !remove.contains(*n))
        .map(|n| (n[4], n[1], n[0], n[0] + n[2], false))
        .chain(after.iter().map(|n| (n[4], n[1], n[0], n[0] + n[2], true)))
        .collect();
    lane.sort_unstable();
    let mut channel = None;
    let (mut last, mut touched) = (0, 0);
    for (ch, pitch, start, end, edit) in lane {
        if channel != Some((ch, pitch)) {
            channel = Some((ch, pitch));
            last = 0;
            touched = 0;
        }
        if start < if edit { last } else { touched } {
            return true;
        }
        last = last.max(end);
        if edit {
            touched = end;
        }
    }
    false
}
#[cfg(test)]
mod tests {
    use super::{Keys, Motion, MusicNote, conflicts, legato, marquee, transform, velocity_ramp};
    const A: MusicNote = [40, 60, 55, 96, 0, 23];
    const B: MusicNote = [100, 61, 40, 4, 0, 97];
    #[test]
    fn coincident_unisons_keep_release_velocity_and_never_expand_a_selection() {
        let short = [40, 60, 35, 96, 0, 23];
        let loud = [40, 60, 55, 97, 0, 23];
        let release = [40, 60, 55, 96, 0, 81];
        let all = [short, A, release, loud, B];
        let group = Keys::from([A, release, B]);
        assert_eq!(super::picked_rows(&all, &group, Some(B)), [B, A, release]);
        let keys = Keys::from([release, B]);
        assert_eq!(super::picked_rows(&all, &keys, Some(B)), [B, release]);
        assert!(super::picked_rows(&[short, A, B], &keys, Some(B)).is_empty());
        assert!(super::picked_rows(&[release, release, B], &keys, Some(B)).is_empty());
    }

    #[test]
    fn release_on_lead_distinguishes_plain_click_and_ctrl_toggle() {
        let group = [B, A];
        assert_eq!(super::click_selection(&group, false, true), [B]);
        assert_eq!(super::click_selection(&group, true, true), [A]);
        assert_eq!(super::click_selection(&group, true, false), group);
        assert!(super::click_selection(&[A], true, true).is_empty());
    }
    #[test]
    fn smallest_painted_notes_still_have_distinct_grips_and_a_body() {
        for duration in [1, 2, 37, 480, 1920] {
            for scale in [0.0625, 0.25, 0.5] {
                let width = super::note_width(duration, scale);
                assert_eq!(super::hit_note(0.5, width), Motion::Start);
                assert_eq!(super::hit_note(width / 2., width), Motion::Move);
                assert_eq!(super::hit_note(width - 0.5, width), Motion::End);
            }
        }
    }

    #[test]
    fn one_tick_neighbors_and_overlap_are_checked_in_the_final_group() {
        let a = [0, 60, 1, 92, 3, 7];
        let b = [1, 60, 1, 45, 3, 31];
        let same_tick = [2, 60, 1, 87, 4, 50];
        let moved = transform(&[a, b], Motion::Move, 1, 0, 3);
        assert_eq!(moved, [[1, 60, 1, 92, 3, 7], [2, 60, 1, 45, 3, 31]]);
        assert!(!conflicts(&[a, b, same_tick], &[a, b], &moved, false));
        assert!(conflicts(&[a, b, same_tick], &[a, b], &moved, true));
        assert!(conflicts(&[a, b], &[a], &moved[..1], false));
        assert_eq!(transform(&moved, Motion::End, 480, 0, 3), moved);
    }

    #[test]
    fn moving_a_chord_preserves_internal_spacing() {
        let src = [A, B];
        let dest = transform(&src, Motion::Move, 999, 999, 180);
        assert_eq!(dest, [[80, 126, 55, 96, 0, 23], [140, 127, 40, 4, 0, 97]]);
        assert_eq!(
            transform(&src, Motion::Move, -999, -999, 180)[0][0..2],
            [0, 0]
        );
        assert_eq!(transform(&src, Motion::Velocity, 0, -10, 180)[1][3], 1);
        assert_eq!(transform(&src, Motion::Velocity, 0, 40, 180)[0][3], 127);
    }
    #[test]
    fn ramp_interpolates_in_time_for_selected_onsets_only() {
        let notes = [
            [12, 63, 90, 88, 2, 53],
            [60, 66, 100, 66, 1, 43],
            [0, 71, 120, 59, 3, 78],
            [12, 64, 96, 44, 1, 62],
            [61, 60, 22, 17, 1, 92],
        ];
        let out = velocity_ramp(&notes, (60, 120), (0, 20));
        assert_eq!(
            out.iter().map(|n| n[3]).collect::<Vec<_>>(),
            [40, 120, 20, 40, 17]
        );
        assert_eq!(out, velocity_ramp(&notes, (0, 20), (60, 120)));
        assert_eq!(out[3], [12, 64, 96, 40, 1, 62]);
        assert_eq!(velocity_ramp(&notes, (60, 50), (60, 21))[1][3], 21);
    }
    #[test]
    fn grips_preserve_opposite_edges() {
        let src = [A, B];
        assert_eq!(
            transform(&src, Motion::Start, 50, 0, 180)[1],
            [139, 61, 1, 4, 0, 97]
        );
        assert_eq!(
            transform(&src, Motion::Start, -999, 0, 180)[0],
            [0, 60, 95, 96, 0, 23]
        );
        assert_eq!(
            transform(&src, Motion::End, 999, 0, 180)[0],
            [40, 60, 95, 96, 0, 23]
        );
        assert_eq!(transform(&src, Motion::End, -999, 0, 180)[1][2], 1);
    }
    #[test]
    fn overlap_only_blocks_collisions_with_edited_rows() {
        let n = [92, 60, 15, 12, 0, 0];
        let mut other = n;
        other[4] = 1;
        assert!(conflicts(&[A], &[A], &[n], true));
        assert!(!conflicts(&[A], &[A], &[n], false));
        assert!(!conflicts(&[A, n], &[A], &[other], true));
        assert!(!conflicts(
            &[A, n],
            &[A],
            &legato(&[A], &[A, n], true, 110),
            false
        ));
        assert_eq!(legato(&[A, B], &[A, B], false, 145)[0][2], 60);
    }
    #[test]
    fn rectangle_intersects_reversed_and_half_open_notes() {
        assert_eq!(marquee(&[A, B], (100, 62), (95, 60), &Keys::new()), [B]);
        assert_eq!(marquee(&[A, B], (100, 62), (94, 60), &Keys::new()), [A, B]);
    }
}
