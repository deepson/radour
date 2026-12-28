// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-01, IO-05. Audio and MIDI channels share one native transaction and one dialog.
use super::*;

const WIDTH: f32 = 668.;
const HEIGHT: f32 = 304.;
#[derive(Copy, Clone, PartialEq, Eq)]
enum Kind {
    Audio,
    Midi,
    Bus,
    MidiBus,
    Vca,
    Foldback,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Audio => crate::tr("Аудио"),
            Self::Bus | Self::MidiBus => crate::tr("Шина"),
            Self::Vca => "VCA %n",
            Self::Foldback => crate::tr("Сценический монитор"),
            Self::Midi => "MIDI",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Audio => "track",
            Self::Bus => "bus",
            Self::MidiBus => "midi_bus",
            Self::Vca => "vca",
            Self::Foldback => "foldback",
            Self::Midi => "midi",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Width,
    Position,
    Instrument,
}
impl Menu {
    fn end(self, kind: Kind) -> u8 {
        match self {
            Self::Width if kind == Kind::Foldback => 2,
            Self::Width => 8,
            Self::Position => 4,
            Self::Instrument if kind == Kind::Midi => 3,
            Self::Instrument => 2,
        }
    }
    fn label(self, n: u8) -> &'static str {
        match self {
            Self::Width => format_name(n),
            Self::Position => duplicate::POSITIONS[usize::from(n - 1)].1,
            Self::Instrument => {
                if n == 3 {
                    crate::tr("Octet · 8 пар")
                } else if n == 2 {
                    "ACE Reasonable Synth"
                } else {
                    crate::tr("– нет –")
                }
            }
        }
    }
}
pub(super) struct Dialog {
    at: Option<Point<Pixels>>,
    name: String,
    count: String,
    edit_name: bool,
    replace: bool,
    width: u8,
    choosing: Option<(Menu, u8)>,
    placement: u8,
    instrument: u8,
    targets: [String; 2],
    kind: Kind,
    master: bool,
    octet_master: bool,
    pair: Option<[String; 2]>,
}

fn format_name(width: u8) -> &'static str {
    match width {
        1 => crate::tr("Моно"),
        2 => crate::tr("Стерео"),
        3 => crate::tr("3 канала"),
        4 => crate::tr("4 канала"),
        5 => crate::tr("5 каналов"),
        6 => crate::tr("6 каналов"),
        7 => crate::tr("7 каналов"),
        _ => crate::tr("8 каналов"),
    }
}

impl Dialog {
    fn current(&self, menu: Menu) -> u8 {
        match menu {
            Menu::Width => self.width,
            Menu::Position => self.placement,
            Menu::Instrument => self.instrument,
        }
    }
    fn open(&mut self, menu: Menu) {
        self.choosing = Some((menu, self.current(menu)));
    }
    fn apply(&mut self, menu: Menu, n: u8) {
        match menu {
            Menu::Width => {
                self.width = n;
                self.pair = None;
            }
            Menu::Position => self.placement = n,
            Menu::Instrument => self.instrument = n,
        }
        self.choosing = None;
    }
    fn midi(&self) -> bool {
        matches!(self.kind, Kind::Midi | Kind::MidiBus)
    }
    fn octet(&self) -> bool {
        self.kind == Kind::Midi && self.instrument == 3
    }
    fn to_master(&self) -> bool {
        if self.pair.is_some() {
            false
        } else if self.octet() {
            self.octet_master
        } else {
            self.master && (!self.midi() || self.instrument != 1)
        }
    }
    fn target(&self) -> &str {
        match self.placement {
            2 => &self.targets[0],
            3 => &self.targets[1],
            _ => "",
        }
    }
    fn number(&self) -> Option<u8> {
        self.count.parse().ok().filter(|n| (1..=16).contains(n))
    }
    fn error(&self) -> Option<&'static str> {
        let name = self.name.trim();
        if !matches!(self.kind, Kind::Vca | Kind::Foldback)
            && matches!(self.placement, 2 | 3)
            && self.target().is_empty()
        {
            Some(crate::tr(
                "Сначала выделите дорожку или выберите другое место",
            ))
        } else if self.number().is_none() {
            Some(crate::tr("Введите количество от 1 до 16"))
        } else if name.is_empty() {
            Some(crate::tr("Введите имя канала"))
        } else if name.len() > 128 || name.contains([':', '/', '\\']) {
            Some(crate::tr("До 128 байт, без знаков : / и \\"))
        } else {
            None
        }
    }
    fn select_type(&mut self, kind: Kind) {
        if self.name == self.kind.name() {
            self.name = kind.name().into()
        }
        if kind == Kind::Foldback && self.kind != kind {
            self.width = 2;
        }
        if kind == Kind::MidiBus && self.instrument == 3 {
            self.instrument = 2;
        }
        self.kind = kind;
        self.pair = None;
    }
    fn focus(&mut self, name: bool) {
        self.edit_name = name;
        self.replace = true;
    }
    fn bump(&mut self, delta: i16) {
        self.count = (i16::from(self.number().unwrap_or(1)) + delta)
            .clamp(1, 16)
            .to_string();
        self.focus(false)
    }
    fn input(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let text = if self.edit_name {
            &mut self.name
        } else {
            &mut self.count
        };
        if ctrl && matches!(key, "a" | "ф") {
            self.replace = true;
            return;
        }
        if matches!(key, "delete" | "backspace") {
            if self.replace {
                text.clear()
            } else {
                text.pop();
            }
            self.replace = false;
            return;
        }
        let input = if ctrl && matches!(key, "v" | "м") {
            cx.read_from_clipboard().and_then(|i| i.text())
        } else if ctrl || k.modifiers.alt {
            None
        } else if key == "space" {
            Some(" ".into())
        } else {
            k.key_char
                .clone()
                .or_else(|| (key.chars().count() == 1).then(|| key.into()))
        };
        if let Some(input) = input {
            for c in input
                .chars()
                .filter(|c| !c.is_control() && (self.edit_name || c.is_ascii_digit()))
            {
                if self.replace {
                    text.clear();
                    self.replace = false;
                }
                if text.len() >= if self.edit_name { 132 } else { 2 } {
                    break;
                }
                text.push(c)
            }
        }
    }
    pub(super) fn status(&self) -> Value {
        if self.kind == Kind::Foldback {
            return json!({"kind":self.kind.key(),"channels":self.width,"name":self.name.trim(),"count":self.number(),"master":false,"at":"last","target":"","instrument":"none"});
        }
        let mut a = json!({"kind":self.kind.key(),"channels":if matches!(self.kind,Kind::Audio|Kind::Bus){self.width}else{1},
               "name":self.name.trim(),"count":self.number(),"master":self.to_master()});
        if self.kind != Kind::Vca && (self.placement != 4 || self.midi()) {
            a["at"] = json!(duplicate::POSITIONS[usize::from(self.placement - 1)].0);
            a["target"] = json!(self.target());
            a["instrument"] = json!(if self.midi() && self.instrument == 3 {
                "octet"
            } else if self.midi() && self.instrument == 2 {
                "reasonable"
            } else {
                "none"
            });
        }
        a
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>) -> Div {
        let (w, h) = v.dimensions;
        let center = self.at.unwrap_or(point(px(w / 2.), px(h / 2.))) + v.modal_shift;
        let x = (f32::from(center.x) - WIDTH / 2.).clamp(0., (w - WIDTH).max(0.));
        let y = (f32::from(center.y) - HEIGHT / 2.).clamp(27., (h - HEIGHT).max(27.));
        let choice = |kind, title: &'static str| {
            div()
                .id(("channel-type", kind as usize))
                .flex_none()
                .w_full()
                .h(px(if v.cinema() { 26. } else { 19. }))
                .pl(px(10.))
                .cursor_pointer()
                .bg(if self.kind == kind {
                    shade(0x519bb7, 0x337892)
                } else {
                    rgb(BLACK).into()
                })
                .text_color(if self.kind == kind {
                    rgb(BLACK)
                } else {
                    rgb(surface(INK))
                })
                .when_some(dialog_style::current(), |b, c| {
                    let chosen = self.kind == kind;
                    b.bg(rgb(if chosen { c.hot() } else { c.base }))
                        .text_color(rgb(if chosen { c.accent } else { c.text }))
                        .hover(|h| h.bg(dialog_style::hover(LANE)))
                })
                .child(title)
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(f) = v.channels.as_mut() {
                        f.select_type(kind)
                    }
                    cx.notify()
                }))
        };
        let entry = |name: bool| {
            let focus = self.edit_name == name;
            let value = if name { &self.name } else { &self.count };
            div()
                .id(("channel-text", name as usize))
                .flex_none()
                .w(px(if name { 140. } else { 38. }))
                .h(px(21.))
                .bg(dialog_style::entry(BLACK))
                .overflow_hidden()
                .border_1()
                .border_color(if focus {
                    dialog_style::accent(0x69b7d5)
                } else {
                    dialog_style::edge(0x252525)
                })
                .cursor_text()
                .child(
                    label(
                        format!("{}{}", value, if focus && !self.replace { "│" } else { "" }),
                        INK,
                    )
                    .px(px(2.))
                    .bg(if focus && self.replace {
                        dialog_style::selected(0x336b85)
                    } else {
                        dialog_style::entry(BLACK)
                    }),
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(f) = v.channels.as_mut() {
                        f.focus(name)
                    }
                    cx.notify()
                }))
        };
        let button = |id: &'static str, t: &'static str, f: fn(&mut Dialog)| {
            tool(cx, id, t, false, move |v, _, _| {
                if let Some(d) = v.channels.as_mut() {
                    f(d)
                }
            })
        };
        let caption = |s: &'static str| label(s, INK).w(px(79.)).pr_1().text_right();
        let left = stack()
            .w(px(193.))
            .h_full()
            .flex_none()
            .child(label(crate::tr("Тип канала"), MUTED).h(px(18.)))
            .child(
                stack()
                    .bg(dialog_style::entry(BLACK))
                    .flex_1()
                    .child(choice(Kind::Audio, crate::tr("Звуковые дорожки")))
                    .child(choice(Kind::Midi, crate::tr("MIDI-дорожки")))
                    .child(choice(Kind::Bus, crate::tr("Звуковые шины")))
                    .child(choice(Kind::MidiBus, crate::tr("MIDI-шины")))
                    .child(choice(Kind::Vca, crate::tr("VCA-мастера")))
                    .child(choice(Kind::Foldback, crate::tr("Сценические мониторы"))),
            );
        let right = stack()
            .flex_1()
            .h_full()
            .gap(px(4.))
            .child(
                stack()
                    .h(px(104.))
                    .p_1()
                    .gap(px(5.))
                    .border_1()
                    .rounded(px(5.))
                    .border_color(dialog_style::edge(0x515151))
                    .child(label(
                        if self.kind == Kind::Foldback {
                            crate::tr("Независимый микс для наушников или сцены.")
                        } else if self.kind == Kind::MidiBus {
                            crate::tr("Объедините MIDI нескольких дорожек на одной шине.")
                        } else if self.kind == Kind::Midi {
                            crate::tr("Создайте MIDI-дорожку с инструментом или без него.")
                        } else if self.kind == Kind::Vca {
                            crate::tr("VCA управляет уровнем, соло и заглушением группы.")
                        } else if self.kind == Kind::Bus {
                            crate::tr("Шина принимает звук с других дорожек и шин.")
                        } else {
                            crate::tr("Создайте одну или несколько звуковых дорожек.")
                        },
                        INK,
                    ))
                    .child(label(
                        if self.kind == Kind::Vca {
                            crate::tr("%n в имени заменяется номером VCA.")
                        } else {
                            crate::tr("Если каналов несколько, к имени добавится номер.")
                        },
                        MUTED,
                    ))
                    .child(label(
                        if self.kind == Kind::Vca {
                            crate::tr("Назначайте каналы в микшере под фейдером.")
                        } else if self.kind == Kind::Foldback {
                            crate::tr("В микшере выберите посылы и выход монитора.")
                        } else if self.midi() && self.instrument == 3 {
                            crate::tr("Восемь стереопар. Выход на мастер суммирует все пары.")
                        } else if self.midi() {
                            crate::tr("Без инструмента выход передаёт MIDI в шину или приложение.")
                        } else {
                            crate::tr("Физические входы выбираются на полосе микшера.")
                        },
                        MUTED,
                    ))
                    .child(label(
                        crate::tr(
                            "Tab — поля ввода     Enter — добавить и закрыть     Esc — отмена",
                        ),
                        MUTED,
                    )),
            )
            .child(label(crate::tr("Конфигурация"), MUTED))
            .child(
                pack()
                    .child(caption(crate::tr("Количество")))
                    .child(entry(false))
                    .child(button("channel-down", "−", |d| d.bump(-1)))
                    .child(button("channel-up", "+", |d| d.bump(1))),
            )
            .child(
                pack()
                    .child(caption(crate::tr("Имя")))
                    .child(entry(true))
                    .when(self.midi(), |p| {
                        p.child(label(crate::tr("Инструмент"), INK).w(px(76.)).text_right())
                            .child(
                                tool(
                                    cx,
                                    "channel-instrument",
                                    format!(
                                        "{}  ▾",
                                        Menu::Instrument.label(self.current(Menu::Instrument))
                                    ),
                                    matches!(self.choosing, Some((Menu::Instrument, _))),
                                    |v, _, _| {
                                        if let Some(d) = v.channels.as_mut() {
                                            d.open(Menu::Instrument)
                                        }
                                    },
                                )
                                .w(px(143.))
                                .px_0(),
                            )
                    })
                    .when(
                        matches!(self.kind, Kind::Audio | Kind::Bus | Kind::Foldback),
                        |p| {
                            p.child(
                                label(crate::tr("Каналы"), INK)
                                    .pr_1()
                                    .w(px(72.))
                                    .text_right(),
                            )
                            .child(
                                tool(
                                    cx,
                                    "channel-width",
                                    format!("{}  ▾", format_name(self.width)),
                                    matches!(self.choosing, Some((Menu::Width, _))),
                                    |v, _, _| {
                                        if let Some(d) = v.channels.as_mut() {
                                            d.open(Menu::Width)
                                        }
                                    },
                                )
                                .w(px(118.)),
                            )
                        },
                    ),
            )
            .when(self.midi() && self.instrument == 1, |p| {
                p.child(
                    pack()
                        .h(px(21.))
                        .child(caption(crate::tr("Выход")))
                        .child(label(crate::tr("MIDI  ·  подключите в микшере"), MUTED).pl_1()),
                )
            })
            .when(
                !matches!(self.kind, Kind::Vca | Kind::Foldback)
                    && (!self.midi() || self.instrument != 1),
                |p| {
                    p.child(
                        pack()
                            .child(caption(crate::tr("Выход")))
                            .child(
                                button(
                                    "channel-patch",
                                    if self.pair.is_some() {
                                        crate::tr("Пара JACK  ▾")
                                    } else if self.to_master() {
                                        crate::tr("Мастер L+R  ▾")
                                    } else {
                                        crate::tr("Не подключать  ▾")
                                    },
                                    |d| {
                                        if d.pair.take().is_some() {
                                            d.master = false;
                                        } else if d.octet() {
                                            d.octet_master = !d.octet_master
                                        } else {
                                            d.master = !d.master
                                        }
                                    },
                                )
                                .w(px(140.)),
                            )
                            .when(
                                matches!(self.kind, Kind::Audio | Kind::Bus) && self.width <= 2,
                                |p| {
                                    let name = self.pair.as_ref().map_or_else(
                                        || crate::tr("Выбрать пару JACK →").to_string(),
                                        |pair| {
                                            format!(
                                                "{} / {}",
                                                pair[0],
                                                pair[1]
                                                    .split_once(':')
                                                    .map_or(&pair[1][..], |x| x.1)
                                            )
                                        },
                                    );
                                    p.child(
                                        tool(
                                            cx,
                                            "channel-jack",
                                            name,
                                            self.pair.is_some(),
                                            |v, _, _| {
                                                let Some(state) = v.state.as_ref() else {
                                                    return;
                                                };
                                                let Some(d) = v.channels.as_mut() else { return };
                                                let pairs = &state.ports.pairs;
                                                let next = d
                                                    .pair
                                                    .as_ref()
                                                    .and_then(|current| {
                                                        pairs.iter().position(|p| p == current)
                                                    })
                                                    .map_or(0, |i| i + 1);
                                                d.pair = pairs.get(next).cloned();
                                                d.master = false;
                                                if pairs.is_empty() {
                                                    v.status =
                                                        crate::tr("Нет доступной пары JACK").into()
                                                }
                                            },
                                        )
                                        .max_w(px(192.))
                                        .truncate(),
                                    )
                                },
                            ),
                    )
                },
            )
            .child(label(self.error().unwrap_or(""), GOLD));
        let dialog = stack()
            .child(v.dialog_title(
                cx,
                crate::tr("Добавить дорожку, шину или VCA"),
                |v| v.channels = None,
            ))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .when(v.cinema(), |b| b.rounded_b(px(7.)))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(0x222222))
            .shadow_lg()
            .p(px(9.))
            .gap(px(6.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .gap(px(6.))
                    .child(left)
                    .child(right),
            )
            .child(
                pack()
                    .when(self.kind == Kind::Foldback, |b| {
                        b.child(label(crate::tr("Позиция    В конце"), MUTED))
                    })
                    .when(!matches!(self.kind, Kind::Vca | Kind::Foldback), |b| {
                        b.child(label(crate::tr("Позиция"), INK).mr_1()).child(
                            tool(
                                cx,
                                "channel-placement",
                                format!("{}   ▾", Menu::Position.label(self.placement)),
                                matches!(self.choosing, Some((Menu::Position, _))),
                                |v, _, _| {
                                    if let Some(d) = v.channels.as_mut() {
                                        d.open(Menu::Position)
                                    }
                                },
                            )
                            .w(px(152.)),
                        )
                    })
                    .child(div().flex_1())
                    .child(tool(
                        cx,
                        "channel-more",
                        crate::tr("Добавить и не закрывать диалог"),
                        false,
                        |v, _, _| v.submit_channels(true),
                    )),
            )
            .child(
                pack()
                    .child(div().flex_1())
                    .child(tool(
                        cx,
                        "channel-cancel",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.channels = None,
                    ))
                    .child(
                        tool(
                            cx,
                            "channel-apply",
                            crate::tr("Добавить и закрыть"),
                            false,
                            |v, _, _| v.submit_channels(false),
                        )
                        .when(self.error().is_none(), dialog_style::primary),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(dialog_style::scrim(0))
            .child(dialog)
            .when_some(self.choosing, |p, (menu, cursor)| {
                let (dx, dy, width) = match menu {
                    Menu::Width => (506., 190., 126.),
                    Menu::Instrument => (510., 190., 150.),
                    Menu::Position => (65., 159., 160.),
                };
                let mut options = stack()
                    .absolute()
                    .left(px(x + dx))
                    .top(px((y + dy)
                        .min(h - 10. - 20. * f32::from(menu.end(self.kind)))
                        .max(0.)))
                    .w(px(width))
                    .occlude()
                    .bg(dialog_style::raised(BAR))
                    .border_1()
                    .border_color(dialog_style::edge(BLACK))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for n in 1..=menu.end(self.kind) {
                    options = options.child(
                        div()
                            .id(("channel-format", n as usize))
                            .h(px(20.))
                            .w_full()
                            .pl(px(4.))
                            .cursor_pointer()
                            .bg(if n == cursor {
                                dialog_style::selected(0x336b85)
                            } else {
                                dialog_style::raised(BAR)
                            })
                            .hover(|e| e.bg(dialog_style::hover(0x397e9b)))
                            .child(format!(
                                "{}  {}",
                                if n == self.current(menu) { "✓" } else { "  " },
                                menu.label(n)
                            ))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                if let Some(d) = v.channels.as_mut() {
                                    d.apply(menu, n);
                                }
                                cx.notify()
                            })),
                    );
                }
                p.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                if let Some(d) = v.channels.as_mut() {
                                    d.choosing = None;
                                }
                                cx.stop_propagation();
                                cx.notify()
                            }),
                        )
                        .child(options),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.channels = None;
                    cx.stop_propagation();
                    cx.notify()
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }
}
impl Live {
    // Draw only in the unused part of the header column. Adding a real
    // sentinel row to the list would alter selection and vertical scrolling.
    pub(super) fn channel_hint(&self) -> impl IntoElement {
        let lanes = self.scroll.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                let n = lanes.item_count();
                let top = if n == 0 {
                    bounds.top()
                } else if let Some(last) = lanes.bounds_for_item(n - 1) {
                    last.bottom().max(bounds.top())
                } else {
                    return;
                };
                let room = bounds.bottom() - top;
                if room < px(98.) {
                    return;
                }
                let center = point(bounds.left() + px(SIDE * 0.56), top + room * 0.5);
                let plus = center - point(px(0.), px(24.));
                for (dx, dy) in [(16., 1.5), (1.5, 16.)] {
                    w.paint_quad(fill(
                        Bounds::new(plus - point(px(dx), px(dy)), size(px(2. * dx), px(2. * dy))),
                        rgb(0x555555),
                    ));
                }
                for (i, s) in [
                    crate::tr("Двойной щелчок"),
                    crate::tr("или правая кнопка мыши"),
                    crate::tr("добавят дорожку,"),
                    crate::tr("шину или VCA"),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut run = w.text_style().to_run(s.len());
                    run.color = rgb(0x999999).into();
                    let text = w.text_system().shape_line(s.into(), px(10.), &[run], None);
                    let pos = point(
                        center.x - text.width * 0.5,
                        center.y + px(12. * i as f32 - 4.),
                    );
                    let _ = text.paint(pos, px(12.), TextAlign::Left, None, w, cx);
                }
            },
        )
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(px(SIDE))
    }
    pub(super) fn empty_header(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let area = self.scroll.viewport_bounds();
        let n = self.scroll.item_count();
        if e.position.x < area.left() + px(SIDE)
            && (n == 0
                || self
                    .scroll
                    .bounds_for_item(n - 1)
                    .is_some_and(|b| e.position.y >= b.bottom()))
        {
            cx.stop_propagation();
            self.add_channels(Some(e.position));
            cx.notify()
        }
    }
    pub(super) fn add_channels(&mut self, at: Option<Point<Pixels>>) {
        if self.gesture.is_some()
            || self.arming
            || self
                .state
                .as_ref()
                .is_none_or(|s| s.punch.is_some() || s.snap.session.transport.rolling)
        {
            self.status = crate::tr("Остановите транспорт перед добавлением каналов").into();
            return;
        }
        self.menu = None;
        self.floating = None;
        let selected = self.marked_lanes();
        let routes = self
            .state
            .iter()
            .flat_map(|s| &s.music.console)
            .filter(|r| selected.contains(&r.id));
        let targets = [
            routes.clone().min_by_key(|r| r.order),
            routes.max_by_key(|r| r.order),
        ]
        .map(|r| r.map(|r| r.id.clone()).unwrap_or_default());
        self.reset_modal();
        self.channels = Some(Dialog {
            targets,
            placement: 4,
            instrument: 2,
            at,
            name: crate::tr("Аудио").into(),
            count: "1".into(),
            edit_name: false,
            replace: true,
            width: 1,
            choosing: None,
            kind: Kind::Audio,
            master: true,
            octet_master: false,
            pair: None,
        })
    }
    fn submit_channels(&mut self, keep: bool) {
        if self.waiting || self.failed || self.offline {
            return;
        }
        let Some(form) = self.channels.as_ref() else {
            return;
        };
        if form.error().is_some() {
            return;
        }
        let mut a = form.status();
        if let Some(ports) = &form.pair {
            a["op"] = json!("device.create_pair");
            a["ports"] = json!(ports);
        } else if form.kind == Kind::Vca {
            a = json!({"op":"console.vca_create","name":form.name.trim(),"count":form.number()});
        } else if a.get("at").is_some() {
            a["op"] = json!("console.create_at");
        } else {
            a["op"] = json!("console.create");
        }
        self.send(Action::Console(a));
        if !keep {
            self.channels = None
        } else if let Some(d) = self.channels.as_mut() {
            d.pair = None;
        }
    }
    pub(super) fn channels_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.channels.as_mut() else {
            return false;
        };
        if let Some((menu, width)) = form.choosing {
            match k.key.as_str() {
                "escape" => form.choosing = None,
                "enter" | "return" => form.apply(menu, width),
                "up" => form.choosing = Some((menu, (width - 1).max(1))),
                "down" => form.choosing = Some((menu, (width + 1).min(menu.end(form.kind)))),
                "home" => form.choosing = Some((menu, 1)),
                "end" => form.choosing = Some((menu, menu.end(form.kind))),
                n => {
                    if let Ok(n @ 1..=8) = n.parse::<u8>()
                        && n <= menu.end(form.kind)
                    {
                        form.choosing = Some((menu, n))
                    }
                }
            }
            return true;
        }
        match k.key.as_str() {
            "escape" => self.channels = None,
            "enter" | "return" => self.submit_channels(k.modifiers.shift),
            "tab" => form.focus(!form.edit_name),
            "up" if !form.edit_name => form.bump(1),
            "down" if !form.edit_name => form.bump(-1),
            _ => form.input(k, cx),
        }
        true
    }
}
