// SPDX-License-Identifier: GPL-3.0-or-later
//! IO-05. Port matrix and quick menu use the same validated engine actions.
use super::*;
use patchbay::Picker;

use connections::{End, connection};
use patchbay::Side;

pub(super) struct Row {
    pub label: String,
    pub cells: Vec<(bool, Action)>,
    pub forget: Option<Value>,
}

// The quick picker and local matrix use the same cells as the global patchbay.
// Read actual channels by type, never use a mixed Audio+MIDI port number.
pub(super) fn endpoints(
    s: &State,
    r: &Strip,
    side: Side,
    page: usize,
    channels: std::ops::Range<u32>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let Side { input, midi } = side;
    if r.master && !input {
        for pair in &s.ports.pairs {
            rows.push(Row {
                label: format!("{}  /  {}", pair[0], pair[1]),
                forget: None,
                cells: vec![(pair == &s.ports.active_output, Action::Output(pair.clone()))],
            });
        }
        return rows;
    }
    let cells = |other: End| {
        channels
            .clone()
            .filter_map(|ch| {
                let local = End::Strip(r, ch);
                if input {
                    connection(other, local, midi)
                } else {
                    connection(local, other, midi)
                }
            })
            .collect()
    };
    if page == 0 {
        for other in &s.music.console {
            if r.id == other.id || (input && other.master) {
                continue;
            }
            for n in 0..(Side {
                input: !input,
                midi,
            })
            .count(other)
            {
                rows.push(Row {
                    label: format!("{}   ·   {}", other.name, n + 1),
                    forget: None,
                    cells: cells(End::Strip(other, n)),
                })
            }
        }
    } else if !r.master {
        let ports = connections::external_ports(s, input, midi, page == 2);
        for port in ports {
            let links: Vec<_> = cells(End::External(port));
            let hints: Vec<_> = channels
                .clone()
                .zip(&links)
                .filter_map(|(n, (on, _))| {
                    let local = End::Strip(r, n);
                    let remote = End::External(port);
                    let (a, b) = if input {
                        (remote, local)
                    } else {
                        (local, remote)
                    };
                    (!on && connections::remembered(a, b, midi)).then(|| (n + 1).to_string())
                })
                .collect();
            let caption = keyboard::caption(port);
            rows.push(Row {
                label: if hints.is_empty() {
                    caption
                } else {
                    format!("○ {} · {caption}", hints.join(","))
                },
                forget: None,
                cells: links,
            })
        }
        // Missing endpoints are labels only. No action may outlive a JACK port.
        for p in &r.io_processors {
            if !midi
                && p.input == input
                && channels.contains(&p.channel)
                && !p.hint.is_empty()
                && !ports.contains(&p.hint)
                && !connections::external_ports(s, input, false, page != 2).contains(&p.hint)
            {
                rows.push(Row {
                    label: crate::i18n::message(
                        "Нет порта EQ {} · {}",
                        &[
                            format_args!("{}", p.channel + 1),
                            format_args!("{}", keyboard::caption(&p.hint)),
                        ],
                    ),
                    cells: Vec::new(),
                    forget: None,
                });
            }
        }
        for h in &r.port_hints {
            if h.input == input
                && h.midi == midi
                && channels.contains(&h.channel)
                && !ports.contains(&h.name)
                && !connections::external_ports(s, input, midi, page != 2).contains(&h.name)
            {
                rows.push(Row {
                    label: crate::i18n::message("Нет порта {} · {}", &[format_args!("{}",h.channel + 1),format_args!("{}",keyboard::caption(&h.name))]),
                    cells: Vec::new(),
                    forget: Some(json!({"op":"device.forget","route":r.id,"input":input,"type":if midi {"midi"}else{"audio"},"channel":h.channel,"port":h.name})),
                });
            }
        }
    }
    rows
}
impl Live {
    pub(super) fn matrix(
        &self,
        cx: &Context<Self>,
        s: &State,
        r: &Strip,
        ports: Side,
        page: usize,
        at: Point<Pixels>,
    ) -> Div {
        let ports = ports.resolve(r);
        let input = ports.input;
        let paired = r.master && !input;
        let n = if paired { 1 } else { ports.count(r) };
        let rows = endpoints(s, r, ports, page, 0..n);
        let width = (312. + n as f32 * 46.)
            .clamp(464., 820.)
            .min(self.dimensions.0 - 12.);
        let height = (rows.len().max(2) as f32 * 25. + 135.)
            .min(558.)
            .min(self.dimensions.1 - 20.);
        let mut tabs = pack().h(px(27.)).flex_none();
        let names: &[&str] = if paired {
            &[crate::tr("Стереопара JACK")]
        } else if r.master {
            &[crate::tr("Каналы")]
        } else {
            &[
                crate::tr("Каналы"),
                crate::tr("Устройства"),
                crate::tr("Приложения"),
            ]
        };
        for (i, name) in names.iter().enumerate() {
            let id = r.id.clone();
            tabs = tabs.child(tool(
                cx,
                ("matrix-tab", i),
                *name,
                page == i,
                move |v, _, _| {
                    v.pick(Picker::Matrix(id.clone(), ports, i), at);
                    v.send(Action::Ports);
                },
            ));
        }
        if !ports.input && !ports.midi && !r.master && !r.foldback && (3..=32).contains(&n) {
            let route = r.id.clone();
            let direct = r.pan_bypass;
            tabs = tabs.child(tool(cx, "matrix-direct", "1:1", direct, move |v, _, _| {
                if !v.waiting {
                    v.send(Action::Console(
                        json!({"op":"console.pan_bypass","route":route,"enabled":!direct}),
                    ));
                }
            }));
        }
        if !ports.input
            && !ports.midi
            && !r.master
            && !r.foldback
            && r.midi_inputs == 0
            && r.midi_outputs == 0
            && (1..=32).contains(&n)
        {
            tabs = tabs.child(div().flex_1()).child(
                label(
                    crate::i18n::message("Вых. {n}", &[format_args!("{n}")]),
                    MUTED,
                )
                .text_size(px(11.))
                .px_1(),
            );
            for (cap, count) in [("−", n - 1), ("+", n + 1)] {
                let rid = r.id.clone();
                let enabled = (1..=32).contains(&count);
                tabs = tabs.child(
                    tool(
                        cx,
                        ("port-count", count as usize),
                        cap,
                        false,
                        move |v, _, _| {
                            if enabled && !v.waiting {
                                v.send(Action::Console(
                                    json!({"op":"console.output_count","route":rid,"count":count}),
                                ));
                            }
                        },
                    )
                    .w(px(25.))
                    .when(!enabled, |el| el.opacity(0.5)),
                );
            }
        }
        let route = r.id.clone();
        let other_id = r.id.clone();
        let side = if input {
            crate::tr("Входы")
        } else {
            crate::tr("Выходы")
        };
        let caption = if input {
            crate::tr("Источники")
        } else {
            crate::tr("Назначения")
        };
        let mut table = stack().id("port-matrix").flex_1().overflow_scroll();
        let mut heading = pack()
            .h(px(24.))
            .flex_none()
            .child(label(caption, MUTED).pl_1().w(px(272.)).flex_none());
        for i in 0..n {
            heading = heading.child(
                label(
                    if paired {
                        "L + R".to_owned()
                    } else if page != 0
                        && !ports.midi
                        && r.io_processors
                            .iter()
                            .any(|fx| fx.input == input && fx.channel == i)
                    {
                        format!("{} EQ", i + 1)
                    } else {
                        format!("{}", i + 1)
                    },
                    GOLD,
                )
                .text_center()
                .w(px(44.))
                .flex_none(),
            );
        }
        table = table.child(heading);
        if rows.is_empty() {
            table = table.child(label(crate::tr("Нет доступных портов"), MUTED).p_2());
        }
        for (i, row) in rows.into_iter().enumerate() {
            let active = row.cells.iter().any(|p| p.0);
            let mut line = pack()
                .h(px(25.))
                .flex_none()
                .bg(if i % 2 == 0 {
                    dialog_style::raised(0x323336)
                } else {
                    dialog_style::raised(0x393a3b)
                })
                .hover(|d| d.bg(dialog_style::hover(0x484b4f)))
                .child(
                    label(row.label.clone(), if active { INK } else { MUTED })
                        .id(("matrix-caption", i))
                        .tooltip(move |_, app| {
                            app.new(|_| icons::Hint(row.label.clone().into())).into()
                        })
                        .truncate()
                        .pl_1()
                        .w(px(272.))
                        .flex_none(),
                );
            if let Some(command) = row.forget {
                line = line.child(
                    tool(
                        cx,
                        ("forget-label", i),
                        crate::tr("Shift · забыть"),
                        false,
                        move |v, w, _| {
                            if !v.waiting && w.modifiers().shift {
                                v.send(Action::Console(command.clone()))
                            }
                        },
                    )
                    .text_size(px(11.)),
                );
            }
            for (on, action) in row.cells {
                let command = std::cell::RefCell::new(Some(action));
                line =
                    line.child(
                        div()
                            .flex()
                            .flex_none()
                            .w(px(44.))
                            .h(px(24.))
                            .items_center()
                            .justify_center()
                            .bg(if on {
                                dialog_style::connected(0x324f42)
                            } else {
                                dialog_style::entry(0x202124)
                            })
                            .cursor_pointer()
                            .hover(|d| d.bg(dialog_style::hover(0x546779)))
                            .child(div().size(px(if on { 13. } else { 7. })).rounded_full().bg(
                                if on {
                                    dialog_style::mint(0x9fe0a2)
                                } else {
                                    dialog_style::quiet(0x535658)
                                },
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if !v.waiting
                                        && let Some(a) = command.take()
                                    {
                                        v.patch_selected(a, e.modifiers.control, e.modifiers.alt)
                                    }
                                    cx.notify();
                                }),
                            ),
                    );
            }
            table = table.child(line);
        }
        stack()
            .absolute()
            .bg(dialog_style::entry(0x292a2b))
            .occlude()
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .p_2()
            .left(px(
                (f32::from(at.x) - 30.).clamp(4., (self.dimensions.0 - width - 4.).max(4.))
            ))
            .top(px(
                (f32::from(at.y) - 26.).clamp(4., (self.dimensions.1 - height - 4.).max(4.))
            ))
            .w(px(width))
            .h(px(height))
            .child(
                pack()
                    .h(px(27.))
                    .flex_none()
                    .child(
                        label(format!("{side} {}   ·   {}", ports.label(), r.name), INK)
                            .truncate()
                            .flex_1(),
                    )
                    .when(ports.other().count(r) > 0, |b| {
                        b.child(tool(
                            cx,
                            "matrix-kind",
                            ports.other().label(),
                            false,
                            move |v, _, _| {
                                v.pick(Picker::Matrix(other_id.clone(), ports.other(), page), at);
                                v.send(Action::Ports);
                            },
                        ))
                    })
                    .child(tool(
                        cx,
                        "matrix-quick",
                        crate::tr("Список"),
                        false,
                        move |v, _, _| v.pick(Picker::Ports(route.clone(), ports, 0), at),
                    ))
                    .child(tool(cx, "matrix-refresh", "↻", false, |v, _, _| {
                        v.send(Action::Ports)
                    }))
                    .child(tool(cx, "matrix-close", "×", false, |v, _, _| {
                        v.floating = None
                    })),
            )
            .child(tabs)
            .child(table)
            .child(
                label(
                    if self.waiting {
                        crate::tr("Обновляю подключения…")
                    } else if paired {
                        crate::tr("Нажмите на пару для переключения выхода мастера")
                    } else if page == 0 {
                        crate::tr(
                            "Щелчок — связь    ·    Ctrl — пара    ·    Alt — заменить назначение",
                        )
                    } else {
                        crate::tr("●  Соединено     ·     ○  Сохранено, подключить вручную")
                    },
                    MUTED,
                )
                .text_size(px(11.))
                .h(px(22.))
                .flex_none(),
            )
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify()
            }))
    }
}
