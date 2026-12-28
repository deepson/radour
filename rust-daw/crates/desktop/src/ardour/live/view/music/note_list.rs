// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-04/05/07: exact numeric note edits and selection transforms.
//! Keep a revision-bound draft. Only Apply writes to the native model.
use super::*;

const HEADERS: [&str; 6] = ["Тик", "Нота", "Длина", "Атака", "Канал", "Отп."];
const WIDTHS: [f32; 6] = [94., 89., 86., 61., 57., 56.];
const ROWS: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Single,
    Ramp,
    Strum,
    Conditional,
}

pub(super) struct Draft {
    clip: String,
    rev: u64,
    selection: Vec<MusicNote>,
    page: usize,
    mode: Mode,
    field: usize,
    values: [i64; 5],
    replace: bool,
    descending: bool,
    compare: usize,
}

fn strum(notes: &[MusicNote], step: i64, descending: bool) -> Vec<MusicNote> {
    let mut order: Vec<_> = (0..notes.len()).collect();
    order.sort_by_key(|&i| {
        (
            notes[i][0],
            if descending {
                -notes[i][1]
            } else {
                notes[i][1]
            },
            notes[i][4],
        )
    });
    let mut out = notes.to_vec();
    let mut first = 0;
    for (j, &i) in order.iter().enumerate() {
        if notes[i][0] != notes[order[first]][0] {
            first = j;
        }
        out[i][0] += (j - first) as i64 * step;
    }
    out
}

impl Draft {
    fn choose_mode(&mut self, mode: Mode) {
        self.mode = mode;
        let n = self.selection[0];
        self.values = match mode {
            Mode::Single => [n[0], n[1], n[2], n[3], n[4] + 1],
            Mode::Ramp => [48, 108, 0, 0, 0],
            Mode::Strum => [30, 0, 0, 0, 0],
            Mode::Conditional => [64, 80, 0, 0, 0],
        };
        self.focus(if mode == Mode::Single { 3 } else { 0 });
    }
    fn focus(&mut self, field: usize) {
        self.field = field;
        self.replace = true;
    }
    fn count(&self) -> usize {
        match self.mode {
            Mode::Single => 5,
            Mode::Strum => 1,
            _ => 2,
        }
    }
    fn set(&mut self, n: i64, replace: bool) {
        let limits = match (self.mode, self.field) {
            (Mode::Single, 0) => (0, 1_000_000_000),
            (Mode::Single, 1) => (0, 127),
            (Mode::Single, 2) => (1, 1_000_000_000),
            (Mode::Single, 4) => (1, 16),
            (Mode::Strum, _) => (1, 1920),
            _ => (1, 127),
        };
        self.values[self.field] = n.clamp(limits.0, limits.1);
        self.replace = replace;
    }
    fn plan(&self) -> (&[MusicNote], Vec<MusicNote>) {
        let [a, b, len, vel, ch] = self.values;
        let src = &self.selection;
        let result = match self.mode {
            Mode::Single => return (&src[..1], vec![[a, b, len, vel, ch - 1, src[0][5]]]),
            Mode::Ramp => {
                let start = src.iter().map(|n| n[0]).min().unwrap();
                let end = src.iter().map(|n| n[0]).max().unwrap();
                note_edit::velocity_ramp(src, (start, a), (end, if end == start { a } else { b }))
            }
            Mode::Strum => strum(src, a, self.descending),
            Mode::Conditional => src
                .iter()
                .copied()
                .map(|mut n| {
                    if match self.compare {
                        0 => n[3] < a,
                        1 => n[3] >= a,
                        _ => n[3] == a,
                    } {
                        n[3] = b;
                    }
                    n
                })
                .collect(),
        };
        (src, result)
    }
}

impl Live {
    pub(super) fn open_note_list(&mut self) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let mut selection = self.roll.picked(c);
        if selection.is_empty() {
            if !self.roll.keys.is_empty() {
                self.status = note_edit::AMBIGUOUS.into();
                return;
            }
            let Some(&n) = c.notes.iter().find(|n| self.roll.shown(n)) else {
                self.status = crate::tr("В этом канале нет нот").into();
                return;
            };
            selection.push(n);
            self.roll.set_notes(&selection);
        }
        let index = c
            .notes
            .iter()
            .filter(|n| self.roll.shown(n))
            .position(|n| *n == selection[0])
            .unwrap_or_default();
        let mut draft = Draft {
            clip: c.id.clone(),
            rev: s.snap.version.revision,
            selection,
            page: index / ROWS,
            mode: Mode::Single,
            field: 3,
            values: [0; 5],
            replace: true,
            descending: false,
            compare: 0,
        };
        draft.choose_mode(Mode::Single);
        self.roll.lanes.editor = None;
        self.roll.channels.open = false;
        self.roll.list = Some(draft);
    }
    fn apply_note_list(&mut self) {
        let Some(d) = self.roll.list.take() else {
            return;
        };
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        if d.clip != c.id || d.rev != s.snap.version.revision || d.selection != self.roll.picked(c)
        {
            self.status = crate::tr("Ноты изменились. Откройте список заново").into();
            return;
        }
        let (from, to) = d.plan();
        if from == to {
            self.status = crate::tr("Ноты без изменений").into();
            return;
        }
        self.commit_notes(d.clip.clone(), from, &to, "change");
    }
    pub(super) fn list_key(&mut self, k: &Keystroke) -> bool {
        let Some(d) = self.roll.list.as_mut() else {
            return false;
        };
        if k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            self.roll.list = None;
            return false;
        }
        let old = d.values[d.field];
        match k.key.as_str() {
            "escape" => self.roll.list = None,
            "enter" | "return" => self.apply_note_list(),
            "up" => d.set(old + 1, true),
            "down" => d.set(old - 1, true),
            "tab" => {
                d.focus((d.field + if k.modifiers.shift { d.count() - 1 } else { 1 }) % d.count())
            }
            "backspace" => d.set(old / 10, false),
            n if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() => {
                let value = if d.replace { 0 } else { old };
                d.set(value * 10 + i64::from(n.as_bytes()[0] - b'0'), false);
            }
            _ => return k.key != "space",
        }
        true
    }
    fn pick_list_note(&mut self, n: MusicNote, i: usize, add: bool) {
        let Some(d) = self.roll.list.as_mut() else {
            return;
        };
        if !add {
            d.selection.clear();
        }
        if add && d.selection.contains(&n) && d.selection.len() > 1 {
            d.selection.retain(|row| *row != n);
        } else {
            d.selection.retain(|row| *row != n);
            d.selection.insert(0, n);
        }
        d.selection[1..].sort_unstable();
        d.choose_mode(Mode::Single);
        d.focus(i.min(4));
        let rows = d.selection.clone();
        self.roll.set_notes(&rows);
    }
    fn pick_pitch(&mut self) {
        let Some(c) = self.state.as_deref().and_then(|s| self.roll.clip(s)) else {
            return;
        };
        let Some(d) = self.roll.list.as_mut() else {
            return;
        };
        let n = d.selection[0];
        d.selection = c
            .notes
            .iter()
            .copied()
            .filter(|r| r[1] == n[1] && r[4] == n[4])
            .collect();
        let rows = d.selection.clone();
        self.roll.set_notes(&rows);
        self.roll.list = None;
    }
    pub(super) fn note_list(&self, cx: &Context<Self>, c: &Clip) -> Option<Div> {
        let d = self.roll.list.as_ref().filter(|d| d.clip == c.id)?;
        let rows: Vec<_> = c
            .notes
            .iter()
            .filter(|n| self.roll.shown(n))
            .copied()
            .collect();
        let n = d.selection[0];
        let last = rows.len().saturating_sub(1) / ROWS;
        let page = d.page.min(last);
        let mut panel = stack()
            .absolute()
            .left(px(4.))
            .bottom(px(43.))
            .w(px(482.))
            .bg(dialog_style::raised(0x303031))
            .p_2()
            .gap(px(4.))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.roll.list = None;
                cx.notify();
            }))
            .child(
                pack()
                    .child(
                        label(
                            crate::i18n::message(
                                "Ноты   ·   {} из {}",
                                &[
                                    format_args!("{}", d.selection.len()),
                                    format_args!("{}", rows.len()),
                                ],
                            ),
                            GOLD,
                        )
                        .flex_1(),
                    )
                    .child(tool(
                        cx,
                        "note-pitch",
                        crate::i18n::message(
                            "Все {} на кан. {}",
                            &[format_args!("{}", name(n[1])), format_args!("{}", n[4] + 1)],
                        ),
                        false,
                        |v, _, _| v.pick_pitch(),
                    ))
                    .child(tool(cx, "note-prev", "‹", false, |v, _, _| {
                        if let Some(d) = v.roll.list.as_mut() {
                            d.page = d.page.saturating_sub(1)
                        }
                    }))
                    .child(label(format!(" {}/{} ", page + 1, last + 1), INK))
                    .child(tool(cx, "note-next", "›", false, move |v, _, _| {
                        if let Some(d) = v.roll.list.as_mut() {
                            d.page = (d.page + 1).min(last)
                        }
                    }))
                    .child(tool(cx, "note-list-close", "×", false, |v, _, _| {
                        v.roll.list = None
                    })),
            );
        let head = |name: &str, i: usize| {
            label(name.to_owned(), MUTED)
                .w(px(WIDTHS[i]))
                .text_size(px(11.))
                .pl_1()
        };
        panel = panel.child(
            pack().children(
                HEADERS
                    .iter()
                    .enumerate()
                    .map(|(i, title)| head(crate::tr(title), i)),
            ),
        );
        let mut table = stack()
            .h(px(ROWS as f32 * 22.))
            .gap_0()
            .flex_none()
            .bg(rgb(0x1e2022));
        for (row, &note) in rows.iter().skip(page * ROWS).take(ROWS).enumerate() {
            let mut line =
                pack()
                    .h(px(22.))
                    .flex_none()
                    .bg(rgb(if self.roll.keys.contains(&note) {
                        0x5c503a
                    } else if row % 2 == 0 {
                        0x232527
                    } else {
                        0x282b2d
                    }));
            for (i, &value) in note.iter().enumerate() {
                let text = match i {
                    1 => format!("{}  {}", value, name(value)),
                    4 => (value + 1).to_string(),
                    _ => value.to_string(),
                };
                line = line.child(
                    label(text, if n == note { GOLD } else { INK })
                        .w(px(WIDTHS[i]))
                        .pl_1()
                        .text_size(px(12.))
                        .cursor_pointer()
                        .hover(|b| b.bg(rgb(0x474949)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.pick_list_note(note, i, e.modifiers.shift);
                                cx.notify();
                            }),
                        ),
                );
            }
            table = table.child(line);
        }
        let mut tabs = pack();
        for (i, (mode, title)) in [
            (Mode::Single, crate::tr("Нота")),
            (Mode::Ramp, crate::tr("Динамика")),
            (Mode::Strum, crate::tr("Перебор")),
            (Mode::Conditional, crate::tr("Условие")),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                tool(
                    cx,
                    ("note-mode", i),
                    title,
                    d.mode == mode,
                    move |v, _, _| {
                        if let Some(d) = v.roll.list.as_mut() {
                            d.choose_mode(mode)
                        }
                    },
                )
                .flex_1(),
            );
        }
        let localized = HEADERS.map(crate::tr);
        let fields: &[&str] = match d.mode {
            Mode::Single => &localized[..5],
            Mode::Ramp => &[crate::tr("Атака в начале"), crate::tr("Атака в конце")],
            Mode::Strum => &[crate::tr("Шаг, тики")],
            Mode::Conditional => &[crate::tr("Если атака"), crate::tr("Установить")],
        };
        let mut values = pack();
        for (i, title) in fields.iter().enumerate() {
            values = values.child(
                stack()
                    .flex_1()
                    .child(label((*title).to_owned(), MUTED).text_size(px(11.)))
                    .child(
                        tool(
                            cx,
                            ("note-number", i),
                            d.values[i].to_string(),
                            i == d.field,
                            move |v, _, _| {
                                if let Some(d) = v.roll.list.as_mut() {
                                    d.focus(i);
                                }
                            },
                        )
                        .w_full()
                        .h(px(24.)),
                    ),
            );
            if d.mode == Mode::Conditional && i == 0 {
                for (j, caption) in ["<", "≥", "="].into_iter().enumerate() {
                    values = values.child(
                        tool(
                            cx,
                            ("vel-compare", j),
                            caption,
                            d.compare == j,
                            move |v, _, _| {
                                if let Some(d) = v.roll.list.as_mut() {
                                    d.compare = j;
                                }
                            },
                        )
                        .w(px(31.)),
                    );
                }
            }
        }
        if d.mode == Mode::Strum {
            for (i, title) in [crate::tr("Снизу вверх"), crate::tr("Сверху вниз")]
                .into_iter()
                .enumerate()
            {
                values = values.child(
                    tool(
                        cx,
                        ("note-direction", i),
                        title,
                        d.descending == (i == 1),
                        move |v, _, _| {
                            if let Some(d) = v.roll.list.as_mut() {
                                d.descending = i == 1;
                            }
                        },
                    )
                    .flex_1(),
                );
            }
        }
        let (from, to) = d.plan();
        let changed = from.iter().zip(&to).filter(|(a, b)| a != b).count();
        let hint = if self
            .state
            .as_deref()
            .is_none_or(|s| s.snap.version.revision != d.rev)
        {
            crate::tr("Сессия изменилась · откройте список заново").into()
        } else if d.mode == Mode::Single {
            crate::i18n::message(
                "{} · ↑ ↓ по 1 · Tab · отпускание {}",
                &[
                    format_args!("{}", name(d.values[1])),
                    format_args!("{}", n[5]),
                ],
            )
        } else {
            crate::i18n::message(
                "Изменится нот   {changed} / {}   ·   Shift + щелчок",
                &[format_args!("{changed}"), format_args!("{}", from.len())],
            )
        };
        Some(
            panel.child(table).child(tabs).child(values).child(
                pack()
                    .child(label(hint, MUTED).text_size(px(11.)).flex_1())
                    .child(tool(
                        cx,
                        "note-cancel",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.roll.list = None,
                    ))
                    .child(tool(
                        cx,
                        "note-apply",
                        crate::tr("Применить"),
                        true,
                        |v, _, _| v.apply_note_list(),
                    )),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::strum;
    #[test]
    fn strum_respects_chords_and_row_identity() {
        let src = [
            [90, 67, 60, 77, 1, 55],
            [0, 62, 70, 88, 0, 22],
            [90, 59, 80, 99, 2, 43],
            [0, 68, 70, 64, 3, 68],
        ];
        let offsets = |down| {
            strum(&src, 12, down)
                .iter()
                .map(|n| n[0])
                .collect::<Vec<_>>()
        };
        assert_eq!(offsets(false), [102, 0, 90, 12]);
        assert_eq!(offsets(true), [90, 12, 102, 0]);
        for (n, m) in src.iter().zip(strum(&src, 12, false)) {
            assert_eq!(n[1..], m[1..]);
        }
    }
}
