// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-04. The visible channel and MPE editing zone belong to the roll.
//! They never change the track's input or playback filter.
use super::*;

const COLORS: [u32; 16] = [
    0xb7514c, 0x327baa, 0x4e8a56, 0x996bbe, 0xb27635, 0x287e7d, 0xaf567e, 0x6472bc, 0x9b6b46,
    0x867734, 0x577998, 0x9b5557, 0x3c8473, 0x875b9c, 0x6a813a, 0x955985,
];

#[derive(Default)]
pub(super) struct Channels {
    pub(super) open: bool,
    pub(super) solo: bool,
    pub(super) color: bool,
    pub(super) zone: Option<&'static str>,
}

impl Roll {
    pub(super) fn note_color(&self, n: MusicNote, normal: u32) -> u32 {
        if self.channels.color {
            COLORS.get(n[4] as usize).copied().unwrap_or(normal)
        } else {
            normal
        }
    }

    pub(super) fn shown(&self, n: &MusicNote) -> bool {
        !self.channels.solo || n[4] == self.channel
    }

    fn set_zone(&mut self, zone: Option<&'static str>) {
        self.channels.zone = zone;
        if self.keys.is_empty() {
            match (zone, self.channel) {
                (Some("lower"), 0) => self.channel = 1,
                (Some("upper"), 15) => self.channel = 14,
                _ => {}
            }
        }
    }
}

impl Live {
    pub(super) fn channel_button(&self, cx: &Context<Self>, drum: bool) -> Div {
        let n = if drum { 10 } else { self.roll.channel + 1 };
        let settings = &self.roll.channels;
        let mode = match settings.zone {
            Some("lower") => "MPE↓",
            Some(_) => "MPE↑",
            None if settings.solo => crate::tr("Один"),
            None => crate::tr("Кан."),
        };
        let select = btn(
            cx,
            "channel",
            format!("{mode} {n}"),
            settings.solo,
            move |v, _, _| {
                if !drum {
                    v.roll.channel = (v.roll.channel + 1) % 16;
                    v.roll.set_notes(&[]);
                }
            },
        )
        .text_size(px(11.))
        .px_0()
        .flex_1();
        let mut cell = row().gap_0().w(px(KEY)).flex_none().child(select);
        if !drum {
            cell = cell.child(
                btn(
                    cx,
                    "channel-menu",
                    "▾",
                    settings.open || settings.zone.is_some(),
                    |v, _, _| {
                        v.roll.lanes.editor = None;
                        v.roll.channels.open = !v.roll.channels.open;
                    },
                )
                .w(px(21.))
                .px_0(),
            );
        }
        cell
    }

    pub(super) fn channel_panel(&self, cx: &Context<Self>, c: &Clip) -> Option<Div> {
        let settings = &self.roll.channels;
        if !settings.open || drums(c) {
            return None;
        }
        let channel = self.roll.channel;
        let mut counts = [0usize; 16];
        for note in &c.notes {
            if let Some(count) = counts.get_mut(note[4] as usize) {
                *count += 1;
            }
        }
        let mut panel = stack()
            .absolute()
            .top(px(68.))
            .left(px(3.))
            .w(px(326.))
            .bg(dialog_style::raised(0x303031))
            .p_2()
            .gap(px(5.))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.roll.channels.open = false;
                cx.notify();
            }))
            .child(
                pack()
                    .child(label(crate::tr("Каналы нот"), GOLD).flex_1())
                    .child(tool(cx, "channel-close", "×", false, |v, _, _| {
                        v.roll.channels.open = false
                    })),
            );
        for row in 0..4 {
            let mut line = pack();
            for i in row * 4..row * 4 + 4 {
                let active = i as i64 == channel;
                line = line.child(
                    tool(
                        cx,
                        ("member", i),
                        format!("{}  ·  {}", i + 1, counts[i]),
                        active,
                        move |v, _, _| {
                            if v.roll.channels.solo && v.roll.channel != i as i64 {
                                v.roll.set_notes(&[]);
                            }
                            v.roll.channel = i as i64;
                        },
                    )
                    .flex_1()
                    .border_b_2()
                    .border_color(rgb(if active { GOLD } else { COLORS[i] })),
                );
            }
            panel = panel.child(line);
        }
        panel = panel
            .child(
                pack()
                    .child(
                        tool(
                            cx,
                            "member-solo",
                            crate::tr("Только этот канал"),
                            settings.solo,
                            |v, _, _| {
                                v.roll.channels.solo = !v.roll.channels.solo;
                                if v.roll.channels.solo {
                                    let channel = v.roll.channel;
                                    v.roll.keys.retain(|n| n[4] == channel);
                                    v.roll.selection = v.roll.keys.first().copied();
                                }
                            },
                        )
                        .flex_1(),
                    )
                    .child(
                        tool(
                            cx,
                            "member-color",
                            crate::tr("Цвет по каналу"),
                            settings.color,
                            |v, _, _| v.roll.channels.color = !v.roll.channels.color,
                        )
                        .flex_1(),
                    ),
            )
            .child(
                pack()
                    .child(
                        tool(
                            cx,
                            "member-pick",
                            crate::i18n::message(
                                "Выбрать ноты · {}",
                                &[format_args!("{}", channel + 1)],
                            ),
                            false,
                            |v, _, _| {
                                if let Some(c) = v.state.as_deref().and_then(|s| v.roll.clip(s)) {
                                    let notes: Vec<_> = c
                                        .notes
                                        .iter()
                                        .copied()
                                        .filter(|n| n[4] == v.roll.channel)
                                        .collect();
                                    v.roll.set_notes(&notes);
                                    v.roll.channels.open = false;
                                }
                            },
                        )
                        .flex_1(),
                    )
                    .child(
                        tool(
                            cx,
                            "member-change",
                            crate::i18n::message(
                                "Перенести на {}",
                                &[format_args!("{}", channel + 1)],
                            ),
                            false,
                            |v, _, _| {
                                let Some(c) = v.state.as_deref().and_then(|s| v.roll.clip(s))
                                else {
                                    return;
                                };
                                let src = v.roll.picked(c);
                                if src.is_empty() {
                                    v.status = crate::tr("Сначала выделите ноты").into();
                                    return;
                                }
                                let mut dst = src.clone();
                                for n in &mut dst {
                                    n[4] = v.roll.channel;
                                }
                                v.roll.channels.open = false;
                                v.commit_notes(c.id.clone(), &src, &dst, "change");
                            },
                        )
                        .flex_1(),
                    ),
            )
            .child(label(crate::tr("Переносить с нотой события MPE"), GOLD));
        let mut zones = pack();
        for (i, (zone, title)) in [
            (None, crate::tr("Выкл.")),
            (Some("lower"), crate::tr("Нижняя")),
            (Some("upper"), crate::tr("Верхняя")),
        ]
        .into_iter()
        .enumerate()
        {
            zones = zones.child(
                tool(
                    cx,
                    ("member-zone", i),
                    title,
                    settings.zone == zone,
                    move |v, _, _| v.roll.set_zone(zone),
                )
                .flex_1(),
            );
        }
        Some(
            panel.child(zones).child(
                label(
                    match settings.zone {
                        Some("lower") => crate::tr("Каналы 2–16 · один голос на канал"),
                        Some(_) => crate::tr("Каналы 1–15 · один голос на канал"),
                        None => crate::tr("Бендер, давление и CC74 остаются на месте"),
                    },
                    MUTED,
                )
                .text_size(px(11.)),
            ),
        )
    }
}
