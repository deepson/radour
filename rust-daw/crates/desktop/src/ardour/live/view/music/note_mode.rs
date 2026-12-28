// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-03. Percussion changes the track's mode. Zoom changes only this editor.
use super::*;

fn visible_range(notes: impl Iterator<Item = i64>, bottom: i64) -> [i64; 2] {
    notes
        .fold(None, |r: Option<[i64; 2]>, n| {
            Some(match r {
                Some([lo, hi]) => [lo.min(n), hi.max(n)],
                None => [n, n],
            })
        })
        .unwrap_or([bottom, bottom + 24])
}

impl Roll {
    pub(super) fn pitch_range(&self, c: &Clip) -> [i64; 2] {
        if drums(c) {
            return [36, 49];
        }
        if !self.fit_notes {
            return [self.bottom, self.bottom + 24];
        }
        visible_range(
            c.notes.iter().filter(|n| self.shown(n)).map(|n| n[1]),
            self.bottom,
        )
    }
}

impl Live {
    pub(super) fn note_mode_button(
        &self,
        cx: &Context<Self>,
        c: &Clip,
        small: bool,
    ) -> Stateful<Div> {
        let before = c.note_mode.clone();
        let clip = c.id.clone();
        let percussion = before == "percussive";
        btn(
            cx,
            "piano-mode",
            if small {
                crate::tr("Удар.")
            } else {
                crate::tr("Ударные")
            },
            percussion,
            move |v, _, _| {
                if !matches!(before.as_str(), "percussive" | "sustained") {
                    v.status = crate::tr("Обновите движок для переключения режима нот").into();
                    return;
                }
                if v.roll.entry.is_some() {
                    v.status = crate::tr("Сначала завершите пошаговый ввод").into();
                    return;
                }
                v.send(Action::Music(
                    json!({"op":"music.note_mode","clip":clip,"before":before,
                "after":if percussion {"sustained"}else{"percussive"}}),
                ));
            },
        )
    }

    pub(super) fn preview_piano_key(&mut self, key: i64) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let transport = &s.snap.session.transport;
        if self.closing || self.waiting {
            return;
        }
        if transport.rolling
            || transport.record_enabled
            || transport.exporting()
            || s.punch.is_some()
        {
            self.status = crate::tr("Остановите транспорт и снимите готовность к записи").into();
            return;
        }
        let channel = if drums(c) { 9 } else { self.roll.channel };
        let note = json!({"clip":c.id,"channel":channel,"key":key,"velocity":self.roll.velocity});
        if self.tx.try_send(Action::PianoKey(note)).is_ok() {
            self.roll.piano_preview = true;
        } else {
            self.status = crate::tr("Очередь MIDI занята").into();
        }
    }

    pub(crate) fn release_piano_preview(&mut self) {
        // The native timer still releases the note if the UI queue is full.
        if std::mem::take(&mut self.roll.piano_preview) {
            let _ = self.tx.try_send(Action::PianoKey(Value::Null));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::visible_range;
    #[test]
    fn fit_includes_extremes_and_keeps_a_useful_empty_window() {
        assert_eq!(
            visible_range([36, 98, 1, 118, 89].into_iter(), 48),
            [1, 118]
        );
        assert_eq!(visible_range([60, 60].into_iter(), 48), [60, 60]);
        assert_eq!(visible_range([127, 0].into_iter(), 48), [0, 127]);
        assert_eq!(visible_range(std::iter::empty(), 103), [103, 127]);
    }
}
