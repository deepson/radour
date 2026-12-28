// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-09. Session key preview using the registry of the running engine.
//! Compare the bracelet in gtk2_ardour/scale_dialog.cc and the Apply
//! button in session_option_editor.cc, Ardour 22ed8656c2533e325322ff11831448e5123e0d4b.
use super::*;
use daw_control::engine::SessionKey;

const TONES: [&str; 12] = [
    "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
];
const PAGE: usize = 10;
// Display text only. Never resolve a scale by the UI translation.
fn caption(name: &str) -> &str {
    match name {
        "Major" => crate::tr("Мажор"),
        "Minor" => crate::tr("Минор"),
        "Dorian" => crate::tr("Дорийский"),
        "Harmonic Minor" => crate::tr("Гармонический минор"),
        "Blues Scale" => crate::tr("Блюзовая гамма"),
        "Melodic Minor Ascending" => crate::tr("Мелодический минор ↑"),
        "Phrygian" => crate::tr("Фригийский"),
        "Lydian" => crate::tr("Лидийский"),
        "Mixolydian" => crate::tr("Миксолидийский"),
        "Locrian" => crate::tr("Локрийский"),
        "Pentatonic Major" => crate::tr("Мажорная пентатоника"),
        "Pentatonic Minor" => crate::tr("Минорная пентатоника"),
        "Chromatic" => crate::tr("Хроматическая"),
        "Neapolitan Minor" => crate::tr("Неаполитанский минор"),
        "Neapolitan Major" => crate::tr("Неаполитанский мажор"),
        "Oriental" => crate::tr("Восточная"),
        "Double Harmonic" => crate::tr("Дважды гармонический"),
        "Enigmatic" => crate::tr("Загадочная"),
        "Hirajoshi" => crate::tr("Хирадзёси"),
        "Hungarian Minor" => crate::tr("Венгерский минор"),
        "Hungarian Major" => crate::tr("Венгерский мажор"),
        "Kumoi" => crate::tr("Кумои"),
        "Iwato" => crate::tr("Ивато"),
        "Hindu" => crate::tr("Индийская"),
        "Spanish 8 Tone" => crate::tr("Испанская восьмитоновая"),
        "Pelog" => crate::tr("Пелог"),
        "Hungarian Gypsy" => crate::tr("Венгерская цыганская"),
        "Overtone" => crate::tr("Обертоны"),
        "Leading Whole Tone" => crate::tr("Целотонная с вводным тоном"),
        "Arabian" => crate::tr("Арабская"),
        "Balinese" => crate::tr("Балийская"),
        "Mohammedan" => crate::tr("Магометанская"),
        "Javanese" => crate::tr("Яванская"),
        "Persian" => crate::tr("Персидская"),
        _ => name,
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pending: Option<(u64, u8, usize)>,
    first: Option<usize>,
}
impl Editor {
    pub fn status(&self) -> Value {
        json!({"pending":self.pending,"first":self.first})
    }
    fn current(&self, k: &SessionKey, rev: u64) -> (u8, usize) {
        if let Some((r, root, index)) = self.pending
            && r == rev
            && index < k.modes.len()
        {
            (root, index)
        } else {
            (
                k.root % 12,
                k.modes
                    .iter()
                    .position(|m| m.intervals == k.intervals)
                    .unwrap_or(0),
            )
        }
    }
    fn choose(&mut self, rev: u64, root: u8, index: usize) {
        self.pending = Some((rev, root, index));
    }
    fn apply(&mut self, k: &SessionKey, rev: u64) -> Option<Action> {
        let (r, root, index) = self.pending.take()?;
        if rev != r {
            return None;
        }
        let mask = k.modes.get(index)?.intervals;
        self.first = None;
        if k.root == root && k.intervals == mask {
            return None;
        }
        Some(Action::Music(
            json!({"op":"session.key","root":root,"intervals":mask}),
        ))
    }
    pub fn press(&mut self, k: &SessionKey, rev: u64, key: &str) -> Option<Option<Action>> {
        let n = k.modes.len();
        if n == 0 {
            return None;
        }
        let (mut root, mut index) = self.current(k, rev);
        match key {
            "escape" if self.pending.is_some() => {
                *self = Self::default();
                return Some(None);
            }
            "enter" | "return" if self.pending.is_some() => return Some(self.apply(k, rev)),
            "left" => root = (root + 11) % 12,
            "right" => root = (root + 1) % 12,
            "up" => index = index.saturating_sub(1),
            "down" => index = (index + 1).min(n - 1),
            "pageup" => index = index.saturating_sub(PAGE),
            "pagedown" => index = (index + PAGE).min(n - 1),
            "home" => index = 0,
            "end" => index = n - 1,
            _ => return None,
        }
        self.first = None;
        self.choose(rev, root, index);
        Some(None)
    }
    pub fn draw(&self, cx: &Context<Live>, k: &SessionKey, rev: u64, width: f32) -> Div {
        let (root, index) = self.current(k, rev);
        let Some(m) = k.modes.get(index) else {
            return div();
        };
        let count = k.modes.len();
        let limit = count.saturating_sub(PAGE);
        let start = self
            .first
            .unwrap_or(index.saturating_sub(PAGE / 2))
            .min(limit);
        let edit = |root: u8, index: usize| {
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if e.button == MouseButton::Left
                    && v.check_mixer_revision(Some(rev))
                    && let Some(settings) = v.settings.as_mut()
                {
                    settings.scale.choose(rev, root, index);
                    cx.notify();
                }
            })
        };
        let mut ring = div().relative().flex_none().size(px(169.));
        for (i, note) in TONES.into_iter().enumerate() {
            let angle = std::f32::consts::TAU * i as f32 / 12.;
            let on = m.intervals & (1 << ((i + 12 - root as usize) % 12)) != 0;
            let tonic = i == root as usize;
            ring = ring.child(
                label(note, INK)
                    .when(tonic || on, |b| b.text_color(rgb(BLACK)))
                    .text_size(px(11.))
                    .text_center()
                    .absolute()
                    .left(px(71. + angle.sin() * 70.))
                    .top(px(71. - angle.cos() * 70.))
                    .size(px(27.))
                    .line_height(px(25.))
                    .rounded_full()
                    .bg(rgb(if tonic {
                        0x96d45b
                    } else if on {
                        0x74b3cb
                    } else {
                        0x292a2b
                    }))
                    .border_1()
                    .border_color(dialog_style::edge(BLACK))
                    .hover(|b| b.border_color(rgb(surface(INK))))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, edit(i as u8, index)),
            );
        }
        ring = ring.child(
            label(TONES[root as usize], INK)
                .absolute()
                .top(px(68.))
                .text_center()
                .text_size(px(22.))
                .line_height(px(32.))
                .h(px(32.))
                .left(px(37.))
                .w(px(95.)),
        );
        let dirty = k.root != root || k.intervals != m.intervals;
        let mut modes = stack()
            .w_full()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .bg(dialog_style::entry(0x191919))
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let delta = f32::from(e.delta.pixel_delta(px(28.)).y);
                if delta != 0.
                    && let Some(s) = v.settings.as_mut()
                {
                    s.scale.first = Some(if delta > 0. {
                        start.saturating_sub(2)
                    } else {
                        (start + 2).min(limit)
                    });
                    cx.notify()
                }
            }));
        for (i, mode) in k.modes.iter().enumerate().skip(start).take(PAGE) {
            modes = modes.child(
                label(
                    format!(
                        " {}  {}",
                        if k.intervals == mode.intervals {
                            "✓"
                        } else {
                            " "
                        },
                        caption(&mode.name)
                    ),
                    INK,
                )
                .text_size(px(11.5))
                .truncate()
                .w_full()
                .h(px(20.))
                .line_height(px(20.))
                .cursor_pointer()
                .when(i == index, |b| b.bg(dialog_style::selected(0x4985a0)))
                .hover(|b| b.bg(dialog_style::hover(0x4c6069)))
                .on_mouse_down(MouseButton::Left, edit(root, i)),
            );
        }
        let change = |v: &mut Live, _: &mut Window, cx: &mut Context<Live>| {
            v.apply_project_key();
            cx.notify();
        };
        let signature = (0..12usize)
            .filter(|i| m.intervals & (1 << *i) != 0)
            .map(|i| TONES[(root as usize + i) % 12])
            .collect::<Vec<_>>()
            .join("  ");
        stack()
            .child(
                label(crate::tr("Двенадцатитоновый строй"), INK)
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD)
                    .h(px(22.)),
            )
            .child(
                pack()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        stack()
                            .w(px(172.))
                            .items_center()
                            .child(ring)
                            .child(
                                label(caption(&m.name).to_owned(), INK)
                                    .text_size(px(11.5))
                                    .max_w(px(170.))
                                    .truncate()
                                    .h(px(20.)),
                            )
                            .child(
                                tool(
                                    cx,
                                    "apply-session-key",
                                    crate::tr("Применить гамму"),
                                    dirty,
                                    change,
                                )
                                .w_full()
                                .h(px(23.)),
                            ),
                    )
                    .child(
                        stack().w(px(width - 372.)).gap(px(2.)).child(modes).child(
                            label(
                                crate::i18n::message(
                                    "{}–{} из {}",
                                    &[
                                        format_args!("{}", start + 1),
                                        format_args!("{}", (start + PAGE).min(count)),
                                        format_args!("{}", count),
                                    ],
                                ),
                                MUTED,
                            )
                            .text_size(px(10.)),
                        ),
                    ),
            )
            .child(label(signature, INK).h(px(20.)).text_size(px(12.)))
            .child(
                label(
                    crate::tr("← →  тоника     ↑ ↓  лад     Enter  применить"),
                    MUTED,
                )
                .text_size(px(11.))
                .truncate(),
            )
    }
}
impl Live {
    fn apply_project_key(&mut self) {
        if let Some(s) = self.state.as_ref()
            && let Some(d) = self.settings.as_mut()
            && let Some(k) = s.music.properties.as_ref().and_then(|p| p.key.as_ref())
            && let Some(action) = d.scale.apply(k, s.snap.version.revision)
        {
            self.send(action)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Editor, SessionKey};
    use daw_control::engine::PitchMode;
    fn major() -> SessionKey {
        SessionKey {
            root: 0,
            intervals: 2741,
            modes: vec![
                PitchMode {
                    name: "Major".into(),
                    intervals: 2741,
                },
                PitchMode {
                    name: "Minor".into(),
                    intervals: 1453,
                },
            ],
        }
    }
    #[test]
    fn membership_wraps_both_at_the_octave_and_at_midi_zero() {
        let mut k = major();
        for r in 0..12 {
            k.root = r;
            for n in 0..=127 {
                assert_eq!(
                    k.contains(n),
                    matches!((n % 12 + 12 - r) % 12, 0 | 2 | 4 | 5 | 7 | 9 | 11)
                );
            }
        }
    }
    #[test]
    fn stale_key_and_cancelled_preview_cannot_change_notes() {
        let k = major();
        let mut draft = Editor::default();
        draft.press(&k, 41, "left");
        draft.press(&k, 41, "down");
        assert_eq!(draft.current(&k, 41), (11, 1));
        assert!(draft.apply(&k, 42).is_none());
        draft.press(&k, 42, "right");
        draft.press(&k, 42, "escape");
        assert!(draft.apply(&k, 42).is_none());
    }
}
