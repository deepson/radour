// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio and MIDI pin wiring. The drawn wires and hit targets use one layout.
//! The graph owner publishes the actual maps after every native edit.
use super::*;
use daw_control::engine::{PinLayout, PinPlane};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pin {
    Input(usize),
    Sink(usize, usize),
    Source(usize, usize),
    Output(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wire(&'static str, usize, usize, usize);
impl Wire {
    fn between(a: Pin, b: Pin) -> Option<Self> {
        use Pin::*;
        Some(match (a, b) {
            (Input(i), Sink(n, j)) | (Sink(n, j), Input(i)) => Self("in", n, j, i),
            (Source(n, j), Output(o)) | (Output(o), Source(n, j)) => Self("out", n, j, o),
            (Input(i), Output(o)) | (Output(o), Input(i)) => Self("thru", 0, o, i),
            _ => return None,
        })
    }
    fn active(self, m: &PinPlane) -> bool {
        let Self(mode, n, j, i) = self;
        let existing = match mode {
            "in" => m.incoming.get(n).and_then(|row| row.get(j)),
            "out" => m.outgoing.get(n).and_then(|row| row.get(j)),
            _ => m.thru.get(j),
        };
        existing == Some(&Some(i as u32))
    }
    fn command(self, m: &PinPlane, midi: bool) -> Value {
        let Self(path, n, j, i) = self;
        let mut edit = json!({"op":"console.pin","path":path,"instance":n,"pin":j,"channel":i,"enabled":!self.active(m)});
        if midi || m.kind.is_some() {
            edit["op"] = json!("console.pin_wire");
            edit["type"] = json!(if midi { "midi" } else { "audio" });
        }
        edit
    }
}
#[derive(Clone)]
pub(super) struct Panel {
    route: String,
    slot: String,
    chosen: Option<Pin>,
    midi: bool,
    sc: Option<usize>,
    external: bool,
    bank: usize,
    scroll: ScrollHandle,
}
impl Panel {
    pub(super) fn navigate(&self, key: &str) -> bool {
        let start = px(0.);
        let end = -self.scroll.max_offset().x;
        let x = self.scroll.offset().x;
        let page = self.scroll.bounds().size.width - px(32.);
        let offset = match key {
            "home" => start,
            "end" => end,
            "left" => x + px(60.),
            "right" => x - px(60.),
            "pageup" => x + page,
            "pagedown" => x - page,
            _ => return false,
        };
        self.scroll
            .set_offset(point(offset.clamp(end, start), px(0.)));
        true
    }
    fn target<'a>(&self, s: &'a State) -> Option<(&'a Strip, &'a Slot, &'a PinLayout)> {
        let r = s.music.console.iter().find(|r| r.id == self.route)?;
        let slot = r.slots.iter().find(|p| p.id == self.slot)?;
        Some((r, slot, slot.pins.as_deref()?))
    }
    fn plane<'a>(&self, layout: &'a PinLayout) -> Option<&'a PinPlane> {
        if self.midi {
            layout.midi.as_ref()
        } else {
            Some(&layout.audio)
        }
    }
    fn node(&self, pin: Pin, pos: (f32, f32), side: bool, cx: &Context<Live>) -> Div {
        let (x, y) = pos;
        let square = matches!(pin, Pin::Input(_) | Pin::Output(_));
        let color = if self.chosen == Some(pin) {
            GOLD
        } else if side {
            0x357899
        } else if self.midi {
            0xd86155
        } else {
            0x598916
        };
        div()
            .absolute()
            .left(px(x - 8.))
            .top(px(y - 8.))
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|b| b.bg(rgba(0xffffff39)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let mut path = PathBuilder::fill();
                        let corners = if square {
                            [(0., 0.), (10., 0.), (10., 10.), (0., 10.)]
                        } else {
                            [(5., 0.), (10., 5.), (5., 10.), (0., 5.)]
                        };
                        for (i, (x, y)) in corners.into_iter().enumerate() {
                            let p = bounds.origin + point(px(x), px(y));
                            if i == 0 {
                                path.move_to(p)
                            } else {
                                path.line_to(p)
                            }
                        }
                        path.close();
                        if let Ok(p) = path.build() {
                            w.paint_path(p, rgb(color));
                        }
                    },
                )
                .size(px(10.)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.pin_click(pin, false, e.modifiers.shift);
                    if e.click_count == 1 {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseUpEvent, _, cx| {
                    v.pin_click(pin, true, e.modifiers.shift);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
    fn graph(&self, slot: &Slot, layout: &PinLayout, frame: f32, cx: &Context<Live>) -> Div {
        use Pin::*;
        let Some(m) = self.plane(layout) else {
            return div();
        };
        let (inputs, outputs, sidechains) = if self.midi {
            (
                slot.midi_in,
                slot.midi_out,
                m.sidechains.unwrap_or(0) as usize,
            )
        } else {
            (slot.inputs, slot.outputs, layout.sc.len())
        };
        let wire_color = if self.midi { 0xd86155 } else { 0x629d16 };
        let n = m.incoming.len();
        let stride = ((m.sinks.len().max(m.sources.len()) + 1) as f32 * 17.).max(59.);
        let width = (n as f32 * stride + 32.)
            .max(frame)
            .max(inputs.max(outputs) as f32 * 17. + 32.);
        // Eight ports fit vertically without moving the audio pins or
        // making the dialog taller. More detectors get their own columns.
        let extra = (sidechains.saturating_sub(1) / 8) as f32 * 17.;
        let bed = width - 32.;
        let step = bed / n.max(1) as f32;
        let mut nodes = vec![];
        let mut wires = vec![];
        let mut graph = div()
            .relative()
            .flex_none()
            .w(px(width + extra))
            .h(px(174.))
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(42.))
                    .w(px(bed))
                    .h(px(117.))
                    .rounded_md()
                    .bg(dialog_style::button(0x4c4c4e)),
            );
        let input = |i: usize| {
            if i >= inputs as usize {
                let j = i - inputs as usize;
                (
                    width - 10. + (j / 8) as f32 * 17.,
                    48. + (j % 8) as f32 * 16.,
                )
            } else {
                (16. + (i as f32 + 0.5) * bed / inputs.max(1) as f32, 37.)
            }
        };
        let output = |i: usize| (16. + (i as f32 + 0.5) * bed / outputs.max(1) as f32, 163.);
        for i in 0..inputs as usize + sidechains {
            let sc = i >= inputs as usize;
            nodes.push((Input(i), input(i), sc));
        }
        for i in 0..outputs as usize {
            nodes.push((Output(i), output(i), false));
            if let Some(Some(s)) = m.thru.get(i) {
                wires.push((input(*s as usize), output(i), true));
            }
        }
        if m.bypass == Some(true) && inputs > 0 && outputs > 0 {
            wires.push((input(0), output(0), true));
        }
        for k in 0..n {
            let origin = 16. + step * k as f32;
            graph = graph.child(
                label(
                    if step < 95. {
                        format!("#{}", k + 1)
                    } else {
                        crate::i18n::message("Экземпляр #{}", &[format_args!("{}", k + 1)])
                    },
                    INK,
                )
                .text_size(px(11.))
                .flex()
                .items_center()
                .justify_center()
                .absolute()
                .left(px(origin + 3.))
                .top(px(82.))
                .h(px(36.))
                .w(px(step - 6.))
                .bg(rgb(0x777777))
                .rounded_sm(),
            );
            for (j, (_, sc)) in m.sinks.iter().enumerate() {
                let p = (
                    origin + step * (j + 1) as f32 / (m.sinks.len() + 1) as f32,
                    82.,
                );
                nodes.push((Sink(k, j), p, *sc));
                if let Some(Some(ch)) = m.incoming[k].get(j) {
                    wires.push((input(*ch as usize), p, false));
                }
            }
            for j in 0..m.sources.len() {
                let p = (
                    origin + step * (j + 1) as f32 / (m.sources.len() + 1) as f32,
                    118.,
                );
                nodes.push((Source(k, j), p, false));
                if let Some(Some(ch)) = m.outgoing[k].get(j) {
                    wires.push((p, output(*ch as usize), false));
                }
            }
        }
        graph = graph
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        for &((x, y), (u, v), thru) in &wires {
                            let pos = |i: usize| {
                                let t = i as f32 / 32.;
                                let x = x + (u - x) * (t * t * (3. - 2. * t));
                                let y = y + (v - y) * t;
                                b.origin + point(px(x), px(y))
                            };
                            let mut p = PathBuilder::stroke(px(1.45));
                            p.move_to(pos(0));
                            for i in 1..=32 {
                                if thru && i % 2 == 0 {
                                    p.move_to(pos(i))
                                } else {
                                    p.line_to(pos(i))
                                }
                            }
                            if let Ok(path) = p.build() {
                                w.paint_path(path, rgb(wire_color));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                label(slot.name.clone(), INK)
                    .absolute()
                    .top(px(137.))
                    .left(px(16.))
                    .text_center()
                    .w(px(bed))
                    .text_size(px(11.))
                    .truncate(),
            );
        for (node, p, side) in nodes {
            graph = graph.child(self.node(node, p, side, cx));
        }
        div()
            .absolute()
            .left(px(157.))
            .top_0()
            .w(px(frame))
            .h(px(177.))
            .child(
                div()
                    .id("port-bed")
                    .track_scroll(&self.scroll)
                    .size_full()
                    .overflow_x_scroll()
                    .child(graph),
            )
    }
    fn title(pin: Pin, m: &PinPlane, inputs: u32) -> String {
        match pin {
            Pin::Input(i) if i >= inputs as usize => crate::i18n::message(
                "Боковой вход {}",
                &[format_args!("{}", 1 + i - inputs as usize)],
            ),
            Pin::Input(i) => crate::i18n::message("Вход {}", &[format_args!("{}", i + 1)]),
            Pin::Output(i) => crate::i18n::message("Выход {}", &[format_args!("{}", i + 1)]),
            Pin::Sink(n, j) => format!(
                "#{} · {}",
                n + 1,
                m.sinks.get(j).map_or(crate::tr("Вход"), |p| &p.0)
            ),
            Pin::Source(n, j) => format!(
                "#{} · {}",
                n + 1,
                m.sources.get(j).map_or(crate::tr("Выход"), |p| p.as_str())
            ),
        }
    }
    fn memory(&self, m: &PinLayout, cx: &Context<Live>) -> Div {
        let bank = self.bank;
        let mut row = pack().absolute().left(px(6.)).top(px(198.)).h(px(21.));
        for (i, key) in ["A", "B", "C"].into_iter().enumerate() {
            let mark = match m.memory[i].as_str() {
                "empty" => "",
                "matching" => "✓",
                "ready" => "•",
                _ => "!",
            };
            row = row.child(
                tool(
                    cx,
                    ("pin-memory", i),
                    format!("{key}{mark}"),
                    i == bank,
                    move |v, _, _| {
                        if let Some(p) = v.pins_mut() {
                            p.bank = i;
                            p.chosen = None;
                            p.sc = None;
                        }
                    },
                )
                .w(px(32.)),
            );
        }
        let status = m.memory[bank].as_str();
        let empty = status == "empty";
        let info = match status {
            "empty" => crate::tr("Свободно"),
            "matching" => crate::tr("Совпадает"),
            "ready" => crate::tr("Сохранено"),
            _ => crate::tr("Проверьте входы"),
        };
        row.child(tool(cx,"pins-store",if empty {crate::tr("Сохранить")}else{crate::tr("Shift · заменить")},false,move |v,w,_|{
            if empty || w.modifiers().shift {
                v.pin_command(json!({"op":"console.pin_memory","bank":bank,"mode":if empty {"store"}else{"replace"}}))
            } else {
                v.status=crate::tr("Сохранённая схема защищена. Для замены удерживайте Shift").into();
            }
        }).w(px(111.)))
        .child(tool(cx,"pins-recall",crate::tr("Вернуть"),false,move |v,_,_|{
            v.pin_command(json!({"op":"console.pin_memory","bank":bank,"mode":"recall"}))
        }).w(px(78.)))
        .child(tool(cx,"pins-erase",crate::tr("Shift · стереть"),false,move |v,w,_|{
            if w.modifiers().shift {v.pin_command(json!({"op":"console.pin_memory","bank":bank,"mode":"erase"}));}
            else {v.status=crate::tr("Для очистки ячейки удерживайте Shift").into();}
        }).w(px(95.)))
        .child(label(info,if status=="incompatible" {GOLD}else{MUTED}).truncate().text_size(px(10.)))
    }
    fn jack_sources(s: &State, m: &PinLayout, i: usize, cx: &Context<Live>) -> Div {
        let linked = m.external_sc.get(i).map_or(&[][..], Vec::as_slice);
        let saved = m.sc_hints.get(i).map_or(&[][..], Vec::as_slice);
        let mut list = stack().flex_none();
        let mut offered = std::collections::BTreeSet::new();
        for (title, names) in [
            (crate::tr("Устройства"), &s.ports.inputs),
            (crate::tr("Приложения"), &s.ports.app_sources),
        ] {
            if names.is_empty() {
                continue;
            }
            list = list.child(
                label(title, GOLD)
                    .px_1()
                    .h(px(19.))
                    .text_size(px(11.))
                    .flex_none(),
            );
            for name in names {
                offered.insert(name);
                let active = linked.contains(name);
                let mark = if active {
                    "✓"
                } else if saved.contains(name) {
                    "○"
                } else {
                    "   "
                };
                let command = json!({"op":"device.pin_patch","port":name,"in":i,"enabled":!active});
                list = list.child(
                    label(format!("{mark} {name}"), if active { GREEN } else { INK })
                        .truncate()
                        .px_1()
                        .h(px(21.))
                        .text_size(px(11.))
                        .flex_none()
                        .cursor_pointer()
                        .hover(|el| el.bg(dialog_style::hover(0x53606b)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.pin_command(command.clone());
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        for (index, name) in saved
            .iter()
            .chain(linked)
            .filter(|n| !offered.contains(*n))
            .enumerate()
        {
            let full = name.clone();
            let command =
                json!({"op":"device.forget","input":true,"type":"audio","channel":i,"port":name});
            let mut row = pack().h(px(21.)).flex_none().child(
                label(
                    crate::i18n::message("Нет · {name}", &[format_args!("{name}")]),
                    MUTED,
                )
                .id(("missing-key", index))
                .tooltip(move |_, app| app.new(|_| icons::Hint(full.clone().into())).into())
                .truncate()
                .px_1()
                .text_size(px(11.))
                .flex_1(),
            );
            if !linked.contains(name) {
                row = row.child(
                    label(crate::tr("Shift · забыть"), GOLD)
                        .px_1()
                        .text_size(px(11.))
                        .flex_none()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if e.modifiers.shift && !v.waiting {
                                    v.pin_command(command.clone());
                                }
                                cx.notify();
                            }),
                        ),
                );
            }
            list = list.child(row);
        }
        list.child(
            label(crate::tr("○  Подключить вручную"), MUTED)
                .px_1()
                .h(px(19.))
                .text_size(px(11.))
                .flex_none(),
        )
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>) -> Div {
        let Some(s) = v.state.as_ref() else {
            return div();
        };
        let Some((r, slot, m)) = self.target(s) else {
            return div();
        };
        let count = m.incoming.len();
        let Some(plane) = self.plane(m) else {
            return div();
        };
        let (inputs, outputs, kind) = if self.midi {
            (slot.midi_in, slot.midi_out, "MIDI")
        } else {
            (slot.inputs, slot.outputs, crate::tr("Аудио"))
        };
        let stride = ((plane.sinks.len().max(plane.sources.len()) + 1) as f32 * 17.).max(59.);
        let sidechains = if self.midi {
            plane.sidechains.unwrap_or(0) as usize
        } else {
            m.sc.len()
        };
        let content = (count as f32 * stride + 32.)
            .max(inputs.max(outputs) as f32 * 17. + 32.)
            .max(151.);
        let frame = content.min((v.dimensions.0 - 350.).clamp(151., 550.));
        let wide = content > frame || sidechains > 8;
        let pins = m.audio.sinks.len()
            + m.audio.sources.len()
            + m.midi
                .as_ref()
                .map_or(0, |p| p.sinks.len() + p.sources.len());
        let limit = (512 / pins.max(1)).min(64);
        let capacity = crate::i18n::message(
            "До {limit} копий · не более 64 экземпляров и 512 пинов аудио и MIDI на вставку",
            &[format_args!("{limit}")],
        );
        let width = frame + 343.;
        let left = (v.dimensions.0 - width - 2.).clamp(0., 314.5);
        let x = frame + 173.;
        let manual = m.manual;
        let strict = m.strict;
        let sc = m.sidechain;
        let slots = m.memory.len() == 3;
        let height = if slots { 224. } else { 201. };
        let open = self.sc.filter(|&i| i < m.sc.len());
        let bounds = gpui::Bounds::new(point(px(left), px(28.)), gpui::size(px(width), px(height)));
        let mut d = div()
            .absolute()
            .left(px(left))
            .top(px(28.))
            .w(px(width))
            .h(px(height))
            .when(slots, |d| d.child(self.memory(m, cx)))
            .bg(dialog_style::raised(BAR))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .when(open.is_none(), |el| {
                el.on_mouse_down_out(cx.listener(|v, _, _, cx| {
                    v.floating = None;
                    cx.notify();
                }))
            })
            .child(
                tool(
                    cx,
                    "pins-manual",
                    crate::tr("Настройка вручную"),
                    manual,
                    move |v, _, _| {
                        v.pin_command(
                            json!({"op":"console.pin_count","count":if manual {0}else{count}}),
                        );
                    },
                )
                .absolute()
                .left(px(6.))
                .top(px(8.))
                .w(px(137.)),
            )
            .child(
                label(
                    crate::i18n::message(
                        "Копии   {count} / {limit}",
                        &[format_args!("{count}"), format_args!("{limit}")],
                    ),
                    INK,
                )
                .id("replica-limit")
                .tooltip(move |_, app| app.new(|_| icons::Hint(capacity.clone().into())).into())
                .absolute()
                .top(px(31.))
                .left(px(9.))
                .text_size(px(11.)),
            )
            .child(
                label(
                    crate::i18n::message(
                        "{kind}  ·  входы {inputs}",
                        &[format_args!("{kind}"), format_args!("{inputs}")],
                    ),
                    INK,
                )
                .absolute()
                .top(px(74.))
                .left(px(9.)),
            )
            .child(
                label(
                    crate::i18n::message(
                        "{kind}  ·  выходы {outputs}",
                        &[format_args!("{kind}"), format_args!("{outputs}")],
                    ),
                    INK,
                )
                .absolute()
                .top(px(94.))
                .left(px(9.)),
            )
            .child(
                if plane.bypass == Some(true) || r.midi_inputs > 0 || r.master {
                    label(
                        if plane.bypass == Some(true) {
                            crate::tr("MIDI 1 → 1 сквозной")
                        } else if strict {
                            crate::tr("Строгий ввод/вывод")
                        } else {
                            crate::tr("Гибкий ввод/вывод")
                        },
                        MUTED,
                    )
                    .absolute()
                    .top(px(114.))
                    .left(px(9.))
                    .text_size(px(11.))
                    .into_any_element()
                } else {
                    let route = r.id.clone();
                    tool(
                        cx,
                        "pins-strict",
                        if strict {
                            crate::tr("Строгий ввод/вывод")
                        } else {
                            crate::tr("Гибкий ввод/вывод")
                        },
                        strict,
                        move |v, _, _| {
                            v.send(Action::Console(
                                json!({"op":"console.strict_io","route":route,"enabled":!strict}),
                            ))
                        },
                    )
                    .absolute()
                    .top(px(114.))
                    .left(px(6.))
                    .w(px(137.))
                    .text_size(px(11.))
                    .into_any_element()
                },
            )
            .child(
                tool(
                    cx,
                    "pins-reset",
                    crate::tr("Сбросить связи"),
                    false,
                    |v, _, _| v.pin_command(json!({"op":"console.pin_default"})),
                )
                .absolute()
                .left(px(6.))
                .top(px(158.))
                .w(px(137.)),
            )
            .child(self.graph(slot, m, frame, cx))
            .child(
                label(r.name.clone(), INK)
                    .absolute()
                    .top(px(8.))
                    .left(px(157.))
                    .w(px(frame))
                    .text_center()
                    .truncate(),
            )
            .child(
                tool(
                    cx,
                    "pins-sc",
                    crate::tr("Боковая цепь"),
                    sc,
                    move |v, _, _| {
                        v.pin_command(json!({"op":"console.pin_sidechain","enabled":!sc}))
                    },
                )
                .absolute()
                .left(px(x))
                .top(px(8.))
                .w(px(136.)),
            )
            .child(
                tool(cx, "pins-close", "×", false, |v, _, _| v.floating = None)
                    .absolute()
                    .top(px(8.))
                    .left(px(x + 139.))
                    .w(px(21.)),
            );
        for (i, (text, n)) in [("+", count + 1), ("−", count.saturating_sub(1))]
            .into_iter()
            .enumerate()
        {
            let enabled = manual && (1..=limit).contains(&n);
            d = d.child(
                tool(cx, ("pin-count", i), text, false, move |v, _, _| {
                    if enabled {
                        v.pin_command(json!({"op":"console.pin_count","count":n}));
                    }
                })
                .absolute()
                .left(px(30. + 66. * i as f32))
                .top(px(46.))
                .w(px(21.))
                .when(!enabled, |el| el.opacity(0.35)),
            );
        }
        if m.midi.as_ref().is_some_and(|p| {
            slot.midi_in + slot.midi_out > 0 || !p.sinks.is_empty() || !p.sources.is_empty()
        }) {
            for (i, label) in [crate::tr("Аудио"), "MIDI"].into_iter().enumerate() {
                let midi = i == 1;
                d = d.child(
                    tool(
                        cx,
                        ("pin-kind", i),
                        label,
                        self.midi == midi,
                        move |v, _, _| {
                            if let Some(p) = v.pins_mut() {
                                p.midi = midi;
                                p.scroll.set_offset(point(px(0.), px(0.)));
                                p.chosen = None;
                                p.sc = None;
                            }
                        },
                    )
                    .absolute()
                    .top(px(133.))
                    .left(px(6. + i as f32 * 70.))
                    .w(px(67.)),
                );
            }
        }
        let hint = self
            .chosen
            .map(|pin| {
                crate::i18n::message(
                    "{}   →   выберите второй порт",
                    &[format_args!("{}", Self::title(pin, plane, inputs))],
                )
            })
            .unwrap_or_else(|| {
                if wide {
                    crate::tr("← →  прокрутка    ·    Home / End  к краям    ·    Ctrl+Z  отмена")
                        .into()
                } else if outputs >= 2 && plane.kind.is_some() {
                    crate::tr("Щелчок или перетаскивание · Shift + два выхода меняет их местами")
                        .into()
                } else {
                    crate::tr("Соедините два порта. Повторный выбор снимает связь.").into()
                }
            });
        d = d.child(
            label(hint, MUTED)
                .absolute()
                .top(px(179.))
                .left(px(8.))
                .w(px(width - 16.))
                .text_size(px(10.))
                .truncate(),
        );
        let mut ports = stack()
            .id("sidechain-ports")
            .absolute()
            .left(px(x))
            .top(px(31.))
            .w(px(160.))
            .max_h(px(143.))
            .overflow_y_scroll();
        for (i, links) in m.sc.iter().enumerate() {
            let mut rows = vec![];
            for (id, j) in links {
                if let Some(src) = s.music.console.iter().find(|r| &r.id == id) {
                    rows.push(format!("{} / {}", src.name, j + 1));
                }
            }
            let mut sends = vec![];
            for (id, key) in &m.keys[i] {
                if let Some(src) = s.music.console.iter().find(|r| &r.id == id)
                    && let Some(delivery) = src.slots.iter().find(|p| &p.id == key)
                {
                    rows.push(crate::i18n::message(
                        "БЦ {}",
                        &[format_args!("{}", src.name)],
                    ));
                    sends.push((src, delivery));
                }
            }
            if let Some(ext) = m.external_sc.get(i) {
                rows.extend(ext.iter().cloned());
            }
            if rows.is_empty() && m.sc_hints.get(i).is_some_and(|h| !h.is_empty()) {
                rows.push(crate::i18n::message(
                    "Вход {} · ○ JACK",
                    &[format_args!("{}", i + 1)],
                ));
            }
            let name = if rows.is_empty() {
                crate::i18n::message("Вход {}   —", &[format_args!("{}", i + 1)])
            } else {
                rows.join(" · ")
            };
            ports = ports.child(
                tool(
                    cx,
                    ("choose-sc", i),
                    name,
                    self.sc == Some(i),
                    move |v, _, _| {
                        if let Some(p) = v.pins_mut() {
                            p.sc = (p.sc != Some(i)).then_some(i);
                            p.external = false;
                            p.chosen = None;
                        }
                    },
                )
                .w_full()
                .overflow_hidden(),
            );
            for (src, delivery) in sends {
                ports = ports.child(v.aux_level(cx, src, delivery));
            }
        }
        if sc && m.port_controls {
            let count = m.sc.len();
            let mut line = pack().h(px(23.)).flex_none();
            if count < 64 {
                line = line.child(
                    tool(
                        cx,
                        "pins-more",
                        crate::tr("+ Вход"),
                        false,
                        move |v, _, _| {
                            v.pin_command(json!({"op":"console.pin_ports","count":count+1}))
                        },
                    )
                    .flex_1(),
                );
            }
            if count > 1 {
                line = line.child(
                    tool(
                        cx,
                        "pins-less",
                        crate::i18n::message("− Вход {count}", &[format_args!("{count}")]),
                        false,
                        move |v, _, _| {
                            v.pin_command(json!({"op":"console.pin_ports","count":count-1}))
                        },
                    )
                    .flex_1(),
                );
            }
            ports = ports.child(line);
        }
        if Live::can_feed_key(slot) {
            let pick = patchbay::Picker::KeySource(r.id.clone(), slot.id.clone());
            ports = ports.child(
                tool(
                    cx,
                    "pins-key",
                    crate::tr("Посыл из…"),
                    false,
                    move |v, _, _| {
                        v.pick(pick.clone(), point(px(left + x - 90.), px(59.)));
                    },
                )
                .w_full(),
            );
        } else if !sc {
            ports = ports.child(
                label(
                    crate::tr("Включите боковую цепь для подключения другой дорожки"),
                    MUTED,
                )
                .w_full()
                .text_size(px(11.))
                .mt_2(),
            );
        }
        d = d.child(ports);
        if let Some(i) = open {
            // Keep the tab buttons still, and make room for a full JACK name
            // next to the explicit action on a missing endpoint.
            let extra = if self.external { 144. } else { 0. };
            let mut list = stack()
                .absolute()
                .top(px(54.))
                .left(px(x - 25. - extra))
                .w(px(187. + extra))
                .bg(dialog_style::raised(BAR))
                .border_1()
                .border_color(dialog_style::edge(BLACK))
                .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
                .shadow_lg()
                .occlude()
                // Options extend below the pin diagram. While this list is
                // open a click is outside only when it misses both bounds.
                .on_mouse_down_out(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    if !bounds.contains(&e.position) {
                        v.floating = None;
                        cx.notify();
                    }
                }));
            let header = pack()
                .pl(px(extra))
                .h(px(22.))
                .flex_none()
                .child(tool(
                    cx,
                    "pins-internal",
                    crate::tr("Внутри"),
                    !self.external,
                    |v, _, _| {
                        if let Some(p) = v.pins_mut() {
                            p.external = false;
                        }
                    },
                ))
                .child(tool(
                    cx,
                    "pins-external",
                    "JACK",
                    self.external,
                    |v, _, _| {
                        if let Some(p) = v.pins_mut() {
                            p.external = true;
                        }
                        v.send(Action::Ports);
                    },
                ))
                .child(tool(cx, "pins-refresh", "↻", false, |v, _, _| {
                    v.send(Action::Ports)
                }));
            if m.external_sc.get(i).is_some() {
                list = list.child(header);
                if self.external {
                    return d.child(
                        list.child(
                            stack()
                                .id("sc-jack-list")
                                .max_h(px(290.))
                                .overflow_y_scroll()
                                .child(Self::jack_sources(s, m, i, cx)),
                        ),
                    );
                }
            }
            let mut options = stack().id("sc-options").max_h(px(290.)).overflow_y_scroll();
            for send in [true, false] {
                options = options.child(
                    label(
                        if send {
                            if m.keys[i].is_empty() {
                                crate::tr("Посыл до фейдера")
                            } else {
                                crate::tr("Посылы · общий вход")
                            }
                        } else {
                            crate::tr("Напрямую с выхода")
                        },
                        GOLD,
                    )
                    .px_1()
                    .text_size(px(11.))
                    .h(px(19.))
                    .flex_none(),
                );
                for src in s
                    .music
                    .console
                    .iter()
                    .filter(|ch| ch.id != r.id && !ch.master && ch.outputs > 0)
                {
                    for j in 0..if send { 1 } else { src.outputs } {
                        let linked = m.sc[i].contains(&(src.id.clone(), j));
                        let key = m.keys[i].iter().find(|p| p.0 == src.id);
                        let enabled = if send { key.is_some() } else { linked };
                        if !enabled
                            && (if send {
                                !m.sc[i].is_empty()
                                    || m.external_count.get(i).is_some_and(|n| *n > 0)
                            } else {
                                !m.keys[i].is_empty()
                            })
                        {
                            continue;
                        }
                        let command = if !send {
                            json!({"op":"console.pin_patch","source":src.id,"out":j,"in":i,"enabled":!linked})
                        } else if let Some((route, slot)) = key {
                            json!({"op":"console.send_remove","route":route,"slot":slot})
                        } else {
                            json!({"op":if m.keys[i].is_empty() {"console.pin_send"}else{"console.pin_mix"},"source":src.id,"in":i})
                        };
                        let text = format!(
                            "{} {}{}",
                            if enabled { "✓" } else { "   " },
                            src.name,
                            if send {
                                String::new()
                            } else {
                                format!(" / {}", j + 1)
                            }
                        );
                        options = options.child(
                            label(text, if enabled { GREEN } else { INK })
                                .truncate()
                                .px_1()
                                .h(px(21.))
                                .flex_none()
                                .cursor_pointer()
                                .hover(|el| el.bg(dialog_style::hover(0x53606b)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| {
                                        cx.stop_propagation();
                                        v.pin_command(command.clone());
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                }
            }
            list = list.child(options);
            d = d.child(list);
        }
        d
    }
}
impl Live {
    pub(in super::super) fn open_pins(&mut self, route: &str, slot: &str) {
        self.float_at(
            Popup::Pins(Box::new(Panel {
                route: route.into(),
                slot: slot.into(),
                chosen: None,
                midi: false,
                sc: None,
                external: false,
                bank: 0,
                scroll: ScrollHandle::new(),
            })),
            point(px(0.), px(0.)),
            String::new(),
        );
    }
    fn pins_mut(&mut self) -> Option<&mut Panel> {
        if let Popup::Pins(p) = &mut self.floating.as_mut()?.menu {
            Some(p)
        } else {
            None
        }
    }
    fn pin_command(&mut self, mut a: Value) {
        let Some(p) = self.pins_mut() else { return };
        p.chosen = None;
        p.sc = None;
        if a["op"] != "console.send_remove" {
            a["route"] = json!(p.route);
            a["slot"] = json!(p.slot);
        }
        self.send(Action::Console(a));
    }
    fn pin_click(&mut self, pin: Pin, up: bool, shift: bool) {
        let Some(p) = self.pins_mut() else { return };
        let prev = p.chosen;
        if up && (prev.is_none() || prev == Some(pin)) {
            return;
        }
        p.sc = None;
        let swap = match (prev, pin) {
            (Some(Pin::Output(a)), Pin::Output(b)) if shift && a != b => Some((a, b)),
            _ => None,
        };
        let wire = prev.and_then(|a| Wire::between(a, pin));
        if wire.is_none() && swap.is_none() {
            if !up {
                p.chosen = (prev != Some(pin)).then_some(pin);
            }
            return;
        }
        let Some(Popup::Pins(p)) = self.floating.as_ref().map(|f| &f.menu) else {
            return;
        };
        let Some(plane) = self
            .state
            .as_ref()
            .and_then(|s| p.target(s))
            .and_then(|(_, _, m)| p.plane(m))
        else {
            return;
        };
        if let Some((a, b)) = swap {
            let mut outgoing = plane.outgoing.clone();
            let mut thru = plane.thru.clone();
            if daw_lab_core::pins::swap_outputs(
                &mut outgoing,
                &mut thru,
                a,
                b,
                plane.bypass == Some(true),
            )
            .is_err()
            {
                self.status =
                    crate::tr("Нельзя поменять эти выходы. Проверьте сквозные каналы и пины")
                        .into();
                return;
            }
            let flatten = |rows: &[Vec<Option<u32>>]| {
                rows.iter()
                    .flatten()
                    .map(|v| v.map_or(-1, i64::from))
                    .collect::<Vec<_>>()
            };
            self.pin_command(json!({"op":"console.pin_map","type":if p.midi {"midi"} else {"audio"},
                "instances":outgoing.len(),"incoming":flatten(&plane.incoming),"outgoing":flatten(&outgoing),
                "thru":flatten(&[thru])}));
        } else if let Some(wire) = wire {
            self.pin_command(wire.command(plane, p.midi));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Pin, Wire};
    #[test]
    fn pin_pairs_work_both_directions_and_never_wire_two_outputs() {
        use Pin::*;
        for (a, b, w) in [
            (Input(2), Sink(1, 1), Wire("in", 1, 1, 2)),
            (Source(0, 1), Output(3), Wire("out", 0, 1, 3)),
            (Input(1), Output(0), Wire("thru", 0, 0, 1)),
        ] {
            assert_eq!(Wire::between(a, b), Some(w));
            assert_eq!(Wire::between(b, a), Some(w));
        }
        assert_eq!(Wire::between(Source(1, 0), Source(0, 1)), None);
    }
}
