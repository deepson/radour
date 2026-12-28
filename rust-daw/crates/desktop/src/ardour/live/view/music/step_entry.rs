// SPDX-License-Identifier: GPL-3.0-or-later
//! STEP-01/02. Like gtk2_ardour/step_editor.cc, advance on attacks or the
//! last release in a chord. Use the actual track input (including linked
//! virtual keys), never the computer key events that produced a note.
use super::*;
use daw_control::engine::MidiChannelFilter;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Straight,
    Dotted,
    Triplet,
}

#[derive(Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
struct Settings {
    denominator: i64,
    shape: Shape,
    chord: bool,
}
impl Settings {
    fn ticks(self) -> i64 {
        // 1920 PPQN. All supported dotted lengths and triplets are exact.
        let base = 7680 / self.denominator;
        match self.shape {
            Shape::Straight => base,
            Shape::Dotted => base * 3 / 2,
            Shape::Triplet => base * 2 / 3,
        }
    }
}

fn next_bar(start: i64, cursor: i64, meter: [i64; 2]) -> Option<i64> {
    let [beats, unit] = meter;
    if !(1..=128).contains(&beats) || !(1..=128).contains(&unit) || 7680 % unit != 0 {
        return None;
    }
    let length = 7680 / unit * beats;
    Some(((start + cursor).div_euclid(length) + 1) * length - start)
}

type Tone = (u8, u8);
#[derive(Default)]
struct Input {
    held: BTreeSet<Tone>,
    chord: BTreeMap<Tone, u8>,
    steps: VecDeque<Vec<MusicNote>>,
}
impl Input {
    fn push(
        &mut self,
        [status, key, velocity]: [u8; 3],
        filter: &MidiChannelFilter,
        chord: bool,
    ) -> Result<(), &'static str> {
        if !matches!(status & 240, 0x80 | 0x90) || key > 127 || velocity > 127 {
            return Ok(());
        }
        let channel = status & 15;
        let dest = match filter.mode.as_str() {
            "all" => channel,
            "filter" if filter.mask & (1 << channel) == 0 => return Ok(()),
            "filter" => channel,
            "force" if filter.mask.count_ones() == 1 => filter.mask.trailing_zeros() as u8,
            _ => return Err(crate::tr("Проверьте фильтр MIDI-входа")),
        };
        let tone = (channel, key);
        let attack = status & 240 == 0x90 && velocity != 0;
        if attack {
            self.chord.insert((dest, key), velocity);
            if chord {
                self.held.insert(tone);
                return Ok(());
            }
        } else if !chord || !self.held.remove(&tone) || !self.held.is_empty() {
            return Ok(());
        }
        if self.steps.len() >= 128 || self.chord.len() > 1024 {
            return Err(crate::tr("Слишком много нот на входе"));
        }
        self.steps.push_back(
            std::mem::take(&mut self.chord)
                .into_iter()
                .map(|((ch, k), v)| [0, k.into(), 0, v.into(), ch.into(), 64])
                .collect(),
        );
        Ok(())
    }
}

pub(super) struct Entry {
    clip: String,
    route: String,
    filter: MidiChannelFilter,
    rev: u64,
    pub(super) cursor: i64,
    settings: Settings,
    ready: bool,
    input: Input,
    last: Vec<MusicNote>,
    sent: Option<Vec<MusicNote>>,
}

impl Entry {
    fn status(&self) -> Value {
        let mut a = json!(self.settings);
        a["clip"] = json!(self.clip);
        a["tick"] = json!(self.cursor);
        a["length"] = json!(self.settings.ticks());
        a["ready"] = json!(self.ready);
        a["held"] = json!(self.input.held.len());
        a["pending"] = json!(self.input.steps.len() + usize::from(self.sent.is_some()));
        a["can_tie"] = json!(!self.last.is_empty());
        a
    }
    fn advance(&mut self, next: i64, end: i64) -> Result<(), &'static str> {
        if !(0..=end).contains(&next) {
            return Err(crate::tr("За границей MIDI-региона"));
        }
        if next != self.cursor {
            self.last.clear();
        }
        self.cursor = next;
        Ok(())
    }
    fn edit(&mut self, c: &Clip, tie: bool) -> Result<Value, &'static str> {
        let length = self.settings.ticks();
        if self.cursor + length > c.length {
            return Err(crate::tr("Шаг выходит за границу региона"));
        }
        let mut after;
        let mut before = vec![];
        if tie {
            if self.last.is_empty()
                || self
                    .last
                    .iter()
                    .any(|n| n[0] + n[2] != self.cursor || !c.notes.contains(n))
            {
                return Err(crate::tr("Сначала введите ноту или аккорд"));
            }
            before = self.last.clone();
            after = before.clone();
            for n in &mut after {
                n[2] += length;
            }
        } else {
            after = self.input.steps.pop_front().ok_or(crate::tr("Нет нот"))?;
            for n in &mut after {
                n[0] = self.cursor;
                n[2] = length;
            }
        }
        self.sent = Some(after);
        Ok(
            json!({"op":"music.notes","clip":self.clip,"mode":if tie {"change"} else {"insert"},
            "before":before,"after":self.sent}),
        )
    }
}

impl Roll {
    pub(super) fn step_status(&self) -> Value {
        self.entry.as_ref().map_or(Value::Null, Entry::status)
    }
    fn follow_step(&mut self, end: i64) {
        if let Some(e) = &self.entry {
            self.page = e.cursor.min(end - 1).max(0) / (16 * self.step);
        }
    }
}

impl Live {
    pub(crate) fn step_command(&mut self, a: &Value) -> Result<(), String> {
        let s = self.state.as_deref().ok_or(crate::tr("Нет сессии"))?;
        let c = self
            .roll
            .clip(s)
            .filter(|c| a["clip"] == c.id)
            .ok_or(crate::tr("Выберите регион в F8"))?;
        let tick = a["tick"]
            .as_i64()
            .ok_or(crate::tr("Укажите позицию шага"))?;
        let settings: Settings =
            serde_json::from_value(a.clone()).map_err(|_| crate::tr("Параметры шага"))?;
        let action = a["action"].as_str().ok_or(crate::tr("Укажите действие"))?;
        if !(0..=c.length).contains(&tick)
            || !matches!(settings.denominator, 1 | 2 | 4 | 8 | 16 | 32 | 64)
        {
            return Err(crate::tr("Проверьте позицию и длительность шага").into());
        }
        if action != "configure"
            && self
                .roll
                .entry
                .as_ref()
                .is_none_or(|e| e.clip != c.id || tick != e.cursor || e.settings != settings)
        {
            return Err(crate::tr("Позиция шага изменилась").into());
        }
        if action == "stop" {
            self.roll.entry = None;
            self.midi_log.steps(None)?;
            return Ok(());
        }
        let transport = &s.snap.session.transport;
        if !self.roll.enabled
            || self.waiting
            || self.gesture.is_some()
            || self.offline
            || self.closing
            || !transport.stopped
            || transport.record_enabled
            || transport.exporting()
            || s.punch.is_some()
        {
            return Err(
                crate::tr("Для пошагового ввода откройте F8 и остановите транспорт").into(),
            );
        }
        if self.roll.source.is_some() {
            return Err(crate::tr("Закройте просмотр источника для пошагового ввода").into());
        }
        if self.roll.tuning.is_some() {
            return Err(crate::tr("Закройте таблицу строя для пошагового ввода").into());
        }
        if self.roll.seq.open {
            return Err(crate::tr("Закройте паттерны для пошагового ввода").into());
        }
        if self.midi_log.panel.visible {
            return Err(crate::tr("Закройте журнал MIDI для пошагового ввода").into());
        }
        if self.roll.channels.zone.is_some() {
            return Err(crate::tr("Отключите MPE перед вводом обычных нот").into());
        }
        if c.locked || s.music.ppqn != 1920 {
            return Err(crate::tr("Этот регион недоступен для ввода нот").into());
        }
        if self.roll.entry.is_none() {
            let input = s
                .music
                .console
                .iter()
                .find(|r| r.id == c.track && r.active && r.midi_inputs == 1 && !r.frozen)
                .and_then(|r| r.midi_filter.as_ref())
                .ok_or(crate::tr("Нужна дорожка с одним MIDI-входом"))?;
            self.roll.entry = Some(Entry {
                clip: c.id.clone(),
                route: c.track.clone(),
                filter: input.input.clone(),
                rev: s.snap.version.revision,
                cursor: tick,
                settings,
                ready: false,
                input: Input::default(),
                last: vec![],
                sent: None,
            });
        }
        let e = self.roll.entry.as_mut().unwrap();
        if e.clip != c.id
            || e.rev != s.snap.version.revision
            || e.sent.is_some()
            || !e.input.held.is_empty()
            || !e.input.steps.is_empty()
        {
            return Err(crate::tr("Отпустите клавиши и дождитесь завершения шага").into());
        }
        match action {
            "configure" => {
                e.advance(tick, c.length)?;
                e.settings = settings;
            }
            "rest" => e.advance(tick + settings.ticks(), c.length)?,
            "bar" => {
                let at = next_bar(c.start, tick, s.music.meter)
                    .filter(|_| s.music.simple)
                    .ok_or(crate::tr("Для перехода нужен постоянный размер и темп"))?;
                e.advance(at, c.length)?;
            }
            "tie" => {
                let cmd = e.edit(c, true)?;
                self.send(Action::Music(cmd));
                return Ok(());
            }
            _ => return Err(crate::tr("Неизвестный шаг").into()),
        }
        self.roll.follow_step(c.length);
        Ok(())
    }

    fn check_steps(&mut self) -> Result<bool, &'static str> {
        let Some(e) = self.roll.entry.as_ref() else {
            self.midi_log.steps(None)?;
            return Ok(false);
        };
        let s = self.state.as_deref().ok_or(crate::tr("Нет сессии"))?;
        let c = self
            .roll
            .clip(s)
            .filter(|c| c.id == e.clip && c.track == e.route && !c.locked)
            .ok_or(crate::tr("Регион изменился"))?;
        let t = &s.snap.session.transport;
        if !self.roll.enabled
            || self.roll.channels.zone.is_some()
            || self.midi_log.panel.visible
            || !t.stopped
            || t.record_enabled
            || t.exporting()
            || s.punch.is_some()
            || self.closing
            || self.offline
        {
            return Err(crate::tr("Пошаговый ввод завершён"));
        }
        let e = self.roll.entry.as_mut().unwrap();
        let was = e.ready;
        if let Some(events) = self.midi_log.steps(Some(&e.route))? {
            e.ready = true;
            for msg in events {
                e.input.push(msg, &e.filter, e.settings.chord)?
            }
        }
        if self.waiting || self.gesture.is_some() {
            return Ok(was != e.ready);
        }
        if let Some(notes) = e.sent.take() {
            // Commit the cursor only after the actual model has acknowledged
            // the complete note diff. A rejected edit must not consume time.
            if s.snap.version.revision == e.rev {
                // Leave the worker's precise rejection visible. Don't replay
                // subsequent attacks one step early after a collision.
                e.input = Input::default();
                return Ok(true);
            }
            if s.snap.version.revision != e.rev + 1 || !notes.iter().all(|n| c.notes.contains(n)) {
                return Err(crate::tr("Не удалось подтвердить шаг. Ввод завершён"));
            }
            e.rev += 1;
            e.cursor += e.settings.ticks();
            e.last = notes.clone();
            self.roll.set_notes(&notes);
            self.roll.follow_step(c.length);
            return Ok(true);
        }
        if e.rev != s.snap.version.revision {
            return Err(crate::tr("Сессия изменена. Ввод завершён"));
        }
        if !e.input.steps.is_empty() {
            match e.edit(c, false) {
                Ok(cmd) => self.send(Action::Music(cmd)),
                Err(reason) => {
                    e.input = Input::default();
                    self.status = reason.into();
                }
            }
            return Ok(true);
        }
        Ok(was != e.ready)
    }

    pub(crate) fn poll_steps(&mut self) -> bool {
        self.check_steps().unwrap_or_else(|msg| {
            self.roll.entry = None;
            let _ = self.midi_log.steps(None);
            self.status = msg.into();
            true
        })
    }

    fn step_action(&mut self, cmd: &Value) {
        if let Err(message) = self.step_command(cmd) {
            self.status = message;
        }
    }
    pub(super) fn step_seek(&mut self, p: i64) {
        let mut cmd = self.roll.step_status();
        cmd["action"] = json!("configure");
        cmd["tick"] = json!(p);
        self.step_action(&cmd);
    }
    pub(super) fn step_button(
        &self,
        cx: &Context<Self>,
        c: &Clip,
        base: i64,
        at: i64,
    ) -> Stateful<Div> {
        let active = self.roll.entry.is_some();
        let cmd = if active {
            let mut a = self.roll.step_status();
            a["action"] = json!("stop");
            a
        } else {
            json!({"clip":c.id,"action":"configure","tick":if (c.start..c.start+c.length).contains(&at){at-c.start}else{base},
                "denominator":4,"shape":"straight","chord":false})
        };
        btn(
            cx,
            "step-entry",
            crate::tr("По шагам"),
            active,
            move |v, _, _| v.step_action(&cmd),
        )
    }
    pub(super) fn step_strip(&self, cx: &Context<Self>) -> Option<Div> {
        let e = self.roll.entry.as_ref()?;
        let mut row = row().h(px(34.)).flex_none().px_2().bg(rgb(0x25282c));
        for (i, d) in [1, 2, 4, 8, 16, 32, 64].into_iter().enumerate() {
            let mut cmd = e.status();
            cmd["action"] = json!("configure");
            cmd["denominator"] = json!(d);
            row = row.child(btn(
                cx,
                ("step-length", i),
                format!("1/{d}"),
                d == e.settings.denominator,
                move |v, _, _| v.step_action(&cmd),
            ));
        }
        for (i, (caption, shape)) in [
            (crate::tr("С точкой"), Shape::Dotted),
            (crate::tr("Триоль"), Shape::Triplet),
        ]
        .into_iter()
        .enumerate()
        {
            let active = e.settings.shape == shape;
            let mut cmd = e.status();
            cmd["action"] = json!("configure");
            cmd["shape"] = json!(if active { Shape::Straight } else { shape });
            row = row.child(btn(
                cx,
                ("step-shape", i),
                caption,
                active,
                move |v, _, _| v.step_action(&cmd),
            ));
        }
        for (action, caption) in [
            ("configure", crate::tr("Аккорд")),
            ("rest", crate::tr("Пауза")),
            ("tie", crate::tr("Продлить")),
            ("bar", crate::tr("К такту")),
        ] {
            let mut cmd = e.status();
            cmd["action"] = json!(action);
            if action == "configure" {
                cmd["chord"] = json!(!e.settings.chord);
            }
            row = row.child(btn(
                cx,
                action,
                caption,
                action == "configure" && e.settings.chord,
                move |v, _, _| v.step_action(&cmd),
            ));
        }
        Some(row.child(label(
            if !e.ready {
                crate::tr("Вход…").to_owned()
            } else if !e.input.held.is_empty() {
                crate::i18n::message("Зажато {}", &[format_args!("{}", e.input.held.len())])
            } else {
                format!("{}  +{}", e.cursor, e.settings.ticks())
            },
            GOLD,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, MidiChannelFilter, Settings, Shape, next_bar};
    #[test]
    fn exact_step_lengths_and_bar_offset() {
        let mut s = Settings {
            denominator: 8,
            shape: Shape::Triplet,
            chord: false,
        };
        assert_eq!(3 * s.ticks(), 1920);
        s.denominator = 64;
        assert_eq!(3 * s.ticks(), 240);
        s.shape = Shape::Dotted;
        assert_eq!(s.ticks(), 180);
        assert_eq!(next_bar(480, 0, [7, 8]), Some(6240));
        assert_eq!(next_bar(480, 6240, [7, 8]), Some(12960));
    }
    #[test]
    fn chord_waits_for_last_key_including_forced_unisons() {
        let mut input = Input::default();
        let filter = MidiChannelFilter {
            mode: "force".into(),
            mask: 1 << 15,
        };
        for msg in [
            [0x90, 50, 70],
            [0x91, 50, 90],
            [0x90, 60, 45],
            [0x80, 50, 34],
            [0x91, 50, 0],
        ] {
            input.push(msg, &filter, true).unwrap();
            assert!(input.steps.is_empty());
        }
        input.push([0x80, 60, 0], &filter, true).unwrap();
        assert_eq!(
            input.steps.pop_front().unwrap(),
            [[0, 50, 0, 90, 15, 64], [0, 60, 0, 45, 15, 64]]
        );
        let filter = MidiChannelFilter {
            mode: "filter".into(),
            mask: 2,
        };
        input.push([0x90, 64, 127], &filter, false).unwrap();
        input.push([0x91, 65, 41], &filter, false).unwrap();
        assert_eq!(input.steps.pop_front().unwrap(), [[0, 65, 0, 41, 1, 64]]);
    }
}
