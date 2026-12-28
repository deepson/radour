// SPDX-License-Identifier: GPL-3.0-or-later
//! STEP-03/04. Banks are saved by Ardour. Selection and the section list
//! are a local draft. One placement creates ordinary, independently editable
//! MIDI notes in the current clip's source.
use super::*;
use daw_control::engine::Pattern;

const BANKS: &[u8; 8] = b"ABCDEFGH";
const TICKS: [u16; 5] = [120, 240, 480, 960, 1920];
const SPANS: [i64; 14] = [
    120, 240, 480, 960, 1920, 3840, 7680, 15360, 19200, 23040, 28800, 30720, 61440, 122880,
];

#[derive(serde::Serialize)]
pub(super) struct Sequence {
    pub(super) open: bool,
    bank: usize,
    row: usize,
    cell: usize,
    tick: i64,
    span: usize,
    count: i64,
    sections: Vec<[i64; 3]>,
}
impl Default for Sequence {
    fn default() -> Self {
        Self {
            open: false,
            bank: 0,
            row: 0,
            cell: 0,
            tick: 0,
            span: 6,
            count: 1,
            sections: vec![],
        }
    }
}
#[derive(Clone, Copy)]
enum Change {
    Add,
    Remove,
    Toggle(usize, usize, bool),
    Delete,
    Adjust(usize, i32),
}
fn template(row: usize) -> Vec<u16> {
    let mut lane = vec![PADS[row].0 as u16, 9, 16, 480];
    lane.extend([0, 75, 0].repeat(16));
    lane
}
fn adjust(v: u16, delta: i32, min: u16, max: u16) -> u16 {
    (i32::from(v) + delta).clamp(min.into(), max.into()) as u16
}
impl Sequence {
    fn section(&self) -> [i64; 3] {
        [self.bank as i64, SPANS[self.span], self.count]
    }
    pub(super) fn status(&self) -> Value {
        if !self.open {
            return Value::Null;
        }
        let mut v = json!(self);
        v["span"] = json!(SPANS[self.span]);
        v
    }
    fn change(&mut self, rows: &mut Pattern, action: Change) {
        match action {
            Change::Add => {
                if rows.len() < 8 {
                    self.row = rows.len();
                    self.cell = 0;
                    rows.push(template(self.row));
                }
                return;
            }
            Change::Remove => {
                if self.row < rows.len() {
                    rows.remove(self.row);
                    self.row = self.row.min(rows.len().saturating_sub(1));
                }
                return;
            }
            Change::Toggle(r, c, _) => {
                self.row = r;
                self.cell = c;
            }
            _ => {}
        }
        let Some(row) = rows.get_mut(self.row) else {
            return;
        };
        let j = 4 + 3 * self.cell;
        match action {
            Change::Toggle(_, _, accent) => {
                if accent {
                    if row[j] == 0 {
                        row[j] = 90;
                    }
                    row[j + 2] = if row[j + 2] == 0 { 24 } else { 0 };
                } else {
                    row[j] = if row[j] == 0 { 90 } else { 0 };
                }
            }
            Change::Delete => row[j] = 0,
            Change::Adjust(index, d) => {
                let (i, min, max) = match index {
                    0 => (0, 0, 127),
                    1 => (1, 0, 15),
                    2 => (2, 1, 16),
                    3 => {
                        let rate = TICKS.iter().position(|v| *v == row[3]).unwrap_or(2);
                        row[3] = TICKS[rate.saturating_add_signed(d as isize).min(4)];
                        return;
                    }
                    4 => (j, 0, 127),
                    5 => (j + 1, 1, 100),
                    _ => (j + 2, 0, 127),
                };
                row[i] = adjust(row[i], d, min, max);
            }
            _ => {}
        }
    }
}

impl Live {
    pub(super) fn sequence_button(&self, cx: &Context<Self>, base: i64) -> Stateful<Div> {
        btn(
            cx,
            "sequence",
            crate::tr("Паттерн"),
            self.roll.seq.open,
            move |v, _, _| {
                if v.roll.entry.is_some() {
                    v.status = crate::tr("Сначала завершите пошаговый ввод").into();
                    return;
                }
                if v.state.as_ref().is_none_or(|s| s.music.patterns.len() != 8) {
                    v.status = crate::tr("Для паттернов требуется новая версия движка").into();
                    return;
                }
                v.roll.tuning = None;
                v.roll.seq.open = !v.roll.seq.open;
                if v.roll.seq.open {
                    v.roll.seq.tick = base;
                }
            },
        )
    }

    fn bank(&self) -> Option<&Pattern> {
        self.state
            .as_ref()?
            .music
            .patterns
            .get(self.roll.seq.bank)?
            .as_ref()
    }

    fn edit_pattern(&mut self, action: Change) {
        if self.waiting || self.closing {
            return;
        }
        let Some(before) = self.bank().cloned() else {
            self.status = crate::tr("Несовместимый паттерн. Выберите другой банк").into();
            return;
        };
        let mut after = before.clone();
        self.roll.seq.change(&mut after, action);
        if after != before {
            self.send(Action::Music(
                json!({"op":"music.pattern_store","bank":self.roll.seq.bank,
                "before":before,"after":after}),
            ));
        }
    }
    pub(super) fn sequence_key(&mut self, k: &Keystroke) -> bool {
        if k.modifiers.control || k.modifiers.platform || k.modifiers.alt {
            return false;
        }
        let seq = &mut self.roll.seq;
        match k.key.as_str() {
            "escape" => seq.open = false,
            "left" => seq.cell = seq.cell.saturating_sub(1),
            "right" => seq.cell = (seq.cell + 1).min(15),
            "up" => seq.row = seq.row.saturating_sub(1),
            "down" => seq.row = (seq.row + 1).min(7),
            "enter" => {
                let action = Change::Toggle(seq.row, seq.cell, k.modifiers.shift);
                self.edit_pattern(action);
            }
            "delete" | "backspace" => self.edit_pattern(Change::Delete),
            _ => return false,
        }
        true
    }

    fn pattern_cells(&self, cx: &Context<Self>, rows: &Pattern) -> Div {
        let seq = &self.roll.seq;
        let mut table = div().flex().flex_col().gap_1();
        let mut head = row()
            .h(px(23.))
            .child(label(crate::tr("Нота  ·  Канал  ·  Цикл"), MUTED).w(px(159.)));
        for i in 0..16 {
            head = head.child(
                label(format!("{}", i + 1), if i % 4 == 0 { GOLD } else { MUTED })
                    .w(px(43.))
                    .text_center(),
            );
        }
        table = table.child(head);
        for (r, values) in rows.iter().enumerate() {
            let title = format!(
                "{}   ·   {}   ·   {} × 1/{}",
                name(values[0].into()),
                values[1] + 1,
                values[2],
                7680 / values[3]
            );
            let mut strip = row().child(
                btn(cx, ("seq-row", r), title, seq.row == r, move |v, _, _| {
                    v.roll.seq.row = r;
                })
                .w(px(159.)),
            );
            for col in 0..16 {
                let [v, _, a] = values[4 + 3 * col..7 + 3 * col].try_into().unwrap();
                let active = col < usize::from(values[2]);
                let color = match (active, v, a) {
                    (false, _, _) => 0x202126,
                    (_, 0, _) if col % 4 == 0 => 0x494850,
                    (_, 0, _) => 0x37383d,
                    (_, _, 0) => 0x356958,
                    _ => 0x94582f,
                };
                let text = if v == 0 {
                    String::new()
                } else {
                    (v + a).min(127).to_string()
                };
                let focus = seq.row == r && seq.cell == col;
                strip = strip.child(
                    div()
                        .id(("seq-cell", r * 16 + col))
                        .w(px(43.))
                        .h(px(27.))
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(if active { INK } else { MUTED }))
                        .bg(rgb(color))
                        .border_1()
                        .border_color(rgb(if focus { GOLD } else { 0x151617 }))
                        .cursor_pointer()
                        .hover(|b| b.border_color(rgb(CYAN)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                v.edit_pattern(Change::Toggle(r, col, e.modifiers.shift));
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |v, _, _, cx| {
                                v.roll.seq.row = r;
                                v.roll.seq.cell = col;
                                cx.notify();
                            }),
                        )
                        .child(text),
                );
            }
            table = table.child(strip);
        }
        table
    }

    fn pattern_tools(&self, cx: &Context<Self>, rows: &Pattern) -> Div {
        let seq = &self.roll.seq;
        let mut line = row().h(px(38.));
        let Some(r) = rows.get(seq.row) else {
            return line.child(label(
                crate::tr("Добавьте ряд или выберите существующий"),
                MUTED,
            ));
        };
        let k = 4 + 3 * seq.cell;
        let controls = [
            crate::i18n::message("Нота {}", &[format_args!("{}", name(r[0].into()))]),
            crate::i18n::message("Канал {}", &[format_args!("{}", r[1] + 1)]),
            crate::i18n::message("Цикл {}", &[format_args!("{}", r[2])]),
            crate::i18n::message("Шаг 1/{}", &[format_args!("{}", 7680 / r[3])]),
            crate::i18n::message("Сила {}", &[format_args!("{}", r[k])]),
            crate::i18n::message("Длина {}%", &[format_args!("{}", r[k + 1])]),
            crate::i18n::message("Акцент +{}", &[format_args!("{}", r[k + 2])]),
        ];
        for (i, title) in controls.into_iter().enumerate() {
            line = line
                .child(
                    btn(cx, ("seq-dec", i), "−", false, move |v, _, _| {
                        v.edit_pattern(Change::Adjust(i, -1))
                    })
                    .px_1(),
                )
                .child(
                    label(title, if i < 4 { INK } else { GOLD })
                        .w(px(82.))
                        .text_center(),
                )
                .child(
                    btn(cx, ("seq-inc", i), "+", false, move |v, _, _| {
                        v.edit_pattern(Change::Adjust(i, 1))
                    })
                    .px_1(),
                );
        }
        line
    }

    fn sequence_controls(&self, cx: &Context<Self>, c: &Clip, linked: usize) -> Div {
        let seq = &self.roll.seq;
        let step = self
            .bank()
            .and_then(|b| b.get(seq.row))
            .map_or(480, |r| i64::from(r[3]));
        let end = c.length;
        let mut line = row().h(px(37.));
        for (i, title) in [
            crate::i18n::message("Начало {}", &[format_args!("{}", seq.tick)]),
            crate::i18n::message("Тиков {}", &[format_args!("{}", SPANS[seq.span])]),
            crate::i18n::message("Повторы {}", &[format_args!("{}", seq.count)]),
        ]
        .into_iter()
        .enumerate()
        {
            for (j, delta) in [-1, 1].into_iter().enumerate() {
                if j == 1 {
                    line = line.child(label(title.clone(), INK).w(px(107.)).text_center());
                }
                line = line.child(btn(
                    cx,
                    ("section-timing", 2 * i + j),
                    if delta < 0 { "−" } else { "+" },
                    false,
                    move |v, _, _| {
                        let p = &mut v.roll.seq;
                        match i {
                            0 => p.tick = (p.tick + step * delta).clamp(0, end),
                            1 => {
                                p.span = p
                                    .span
                                    .saturating_add_signed(delta as isize)
                                    .min(SPANS.len() - 1)
                            }
                            _ => p.count = (p.count + delta).clamp(1, 256),
                        }
                    },
                ));
            }
        }
        let section = seq.section();
        line = line
            .child(btn(
                cx,
                "seq-append",
                crate::tr("+ Раздел"),
                false,
                move |v, _, _| {
                    if v.roll.seq.sections.len() < 32 {
                        v.roll.seq.sections.push(section);
                    }
                },
            ))
            .child(btn(
                cx,
                "seq-pop",
                crate::tr("Убрать последний"),
                false,
                |v, _, _| {
                    v.roll.seq.sections.pop();
                },
            ));
        let single = [section];
        let parts = if seq.sections.is_empty() {
            single.as_slice()
        } else {
            seq.sections.as_slice()
        };
        let target = seq.tick + parts.iter().map(|p| p[1] * p[2]).sum::<i64>();
        let cmd = json!({"op":"music.sequence","clip":c.id,"tick":seq.tick,"sections":parts});
        let label_apply = if seq.sections.is_empty() {
            crate::tr("Вставить паттерн")
        } else {
            crate::tr("Вставить цепочку")
        };
        line = line.child(btn(
            cx,
            "seq-place",
            label_apply,
            target <= end,
            move |v, _, _| v.send(Action::Music(cmd.clone())),
        ));
        let chain = parts
            .iter()
            .map(|p| format!("{} {}×{}", BANKS[p[0] as usize] as char, p[1], p[2]))
            .collect::<Vec<_>>()
            .join("   →   ");
        div()
            .flex()
            .flex_col()
            .gap_1()
            .mt_2()
            .child(label(
                crate::i18n::message(
                    "В регион   ·   {} / {} тиков   ·   связанных копий {linked}",
                    &[
                        format_args!("{}", target),
                        format_args!("{}", end),
                        format_args!("{linked}"),
                    ],
                ),
                if target <= end { CYAN } else { 0xe2846b },
            ))
            .child(line)
            .child(label(chain, GOLD))
    }

    pub(super) fn sequence_view(
        &self,
        cx: &Context<Self>,
        s: &State,
        c: &Clip,
        top: Div,
        linked: usize,
    ) -> Div {
        let seq = &self.roll.seq;
        let mut banks = row()
            .h(px(37.))
            .child(label(crate::tr("Паттерны сессии"), INK));
        for (i, &bank) in BANKS.iter().enumerate() {
            let name = format!(
                "{}{}",
                bank as char,
                match s.music.patterns.get(i) {
                    Some(Some(rows)) if rows.is_empty() => "",
                    Some(Some(_)) => " •",
                    _ => " ?",
                }
            );
            banks = banks.child(
                btn(
                    cx,
                    ("pattern-bank", i),
                    name,
                    seq.bank == i,
                    move |v, _, _| {
                        v.roll.seq.bank = i;
                        v.roll.seq.row = 0;
                        v.roll.seq.cell = 0;
                    },
                )
                .w(px(39.)),
            );
        }
        let body = if let Some(rows) = self.bank() {
            banks = banks
                .child(btn(
                    cx,
                    "seq-add",
                    crate::tr("+ Ряд"),
                    false,
                    |v, _, _| v.edit_pattern(Change::Add),
                ))
                .child(btn(
                    cx,
                    "seq-remove",
                    crate::tr("Удалить ряд"),
                    false,
                    |v, _, _| v.edit_pattern(Change::Remove),
                ));
            div().flex().flex_col().gap_1()
                .child(self.pattern_cells(cx,rows))
                .child(self.pattern_tools(cx,rows))
                .child(label(crate::tr("Щелчок — нота или пауза    ·    Shift — акцент    ·    Правая кнопка — выбрать шаг    ·    Esc — к нотам"),MUTED))
                .child(self.sequence_controls(cx,c,linked))
        } else {
            div().child(label(
                crate::tr("Этот банк сохранён в другом формате"),
                MUTED,
            ))
        };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.instruments(cx, s, c))
            .child(
                div().flex().flex_col().flex_1().min_w_0().child(top).child(
                    div()
                        .id("seq-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .p_3()
                        .bg(rgb(0x24252a))
                        .child(div().min_w(px(970.)).child(banks).child(body)),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Sequence};
    #[test]
    fn shorter_cycles_keep_hidden_hits_and_accents() {
        let mut seq = Sequence::default();
        let mut rows = vec![];
        seq.change(&mut rows, Change::Add);
        seq.change(&mut rows, Change::Toggle(0, 15, true));
        seq.change(&mut rows, Change::Adjust(2, -1));
        assert_eq!(rows[0][2], 15);
        assert_eq!(&rows[0][49..], &[90, 75, 24]);
        seq.change(&mut rows, Change::Adjust(2, 1));
        assert_eq!(rows[0][2], 16);
        assert_eq!(&rows[0][49..], &[90, 75, 24]);
    }
}
