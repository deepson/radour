// SPDX-License-Identifier: GPL-3.0-or-later
//! Native port event log. See gtk2_ardour/midi_tracer.cc at
//! 22ed8656c2533e325322ff11831448e5123e0d4b (Ardour).
use super::*;
use auxiliary::Chrome;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::Instant;

#[derive(Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Port {
    route: String,
    input: bool,
    channel: u32,
}
impl Port {
    fn caption(&self, s: &State) -> Option<String> {
        if self.route.is_empty() {
            return (self.channel == 0).then(|| keyboard::caption("x-virtual-keyboard"));
        }
        let r = s.music.console.iter().find(|r| r.id == self.route)?;
        let (name, count) = if self.input {
            ("in", r.midi_inputs)
        } else {
            ("out", r.midi_outputs)
        };
        (self.channel < count).then(|| format!("{}/midi_{name} {}", r.name, self.channel + 1))
    }
    fn all(s: &State) -> Vec<Self> {
        let mut list = vec![Self::default()];
        for r in &s.music.console {
            for (input, count) in [(true, r.midi_inputs), (false, r.midi_outputs)] {
                for channel in 0..count {
                    list.push(Self {
                        route: r.id.clone(),
                        input,
                        channel,
                    })
                }
            }
        }
        list
    }
}
#[derive(Clone, Deserialize, Serialize)]
struct Message(i64, u64, Vec<u8>);
#[derive(Deserialize)]
struct Report {
    events: Vec<Message>,
    dropped: u64,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    All,
    Notes,
    Cc,
    Pressure,
    Pitch,
    Program,
    Sysex,
    System,
}

impl Kind {
    const ITEMS: [Self; 8] = [
        Self::All,
        Self::Notes,
        Self::Cc,
        Self::Pressure,
        Self::Pitch,
        Self::Program,
        Self::Sysex,
        Self::System,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => crate::tr("Все события"),
            Self::Notes => crate::tr("Ноты"),
            Self::Cc => crate::tr("Контроллеры"),
            Self::Pressure => crate::tr("Давление"),
            Self::Pitch => crate::tr("Бендер"),
            Self::Program => crate::tr("Программы"),
            Self::Sysex => "SysEx",
            Self::System => crate::tr("Системные"),
        }
    }

    fn from_status(status: u8) -> Self {
        match status {
            0x80..=0x9f => Self::Notes,
            0xa0..=0xaf | 0xd0..=0xdf => Self::Pressure,
            0xb0..=0xbf => Self::Cc,
            0xc0..=0xcf => Self::Program,
            0xe0..=0xef => Self::Pitch,
            0xf0 => Self::Sysex,
            _ => Self::System,
        }
    }
}

#[derive(Copy, Clone, Deserialize)]
struct Filter {
    kind: Kind,
    channel: i8,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            kind: Kind::All,
            channel: -1,
        }
    }
}

impl Filter {
    fn accepts(self, item: &Message) -> bool {
        let Some(&status) = item.2.first() else {
            return false;
        };
        (self.kind == Kind::All || self.kind == Kind::from_status(status))
            && (self.channel == -1 || (status < 0xf0 && status & 15 == self.channel as u8))
    }

    fn channel_free(self) -> bool {
        matches!(self.kind, Kind::Sysex | Kind::System)
    }

    fn choose(&mut self, kind: Kind) {
        self.kind = kind;
        if self.channel_free() {
            self.channel = -1;
        }
    }

    fn step(&mut self, channel: bool, backwards: bool) {
        if channel {
            if self.channel_free() {
                self.kind = Kind::All;
            }
            self.channel = (self.channel + if backwards { 17 } else { 2 }) % 17 - 1;
        } else {
            let at = Kind::ITEMS
                .iter()
                .position(|k| *k == self.kind)
                .unwrap_or(0);
            let n = Kind::ITEMS.len();
            self.choose(Kind::ITEMS[(at + if backwards { n - 1 } else { 1 }) % n]);
        }
    }
}

pub(super) struct Journal {
    filter: Filter,
    pub panel: auxiliary::Panel<Tracer>,
    port: Port,
    enabled: bool,
    decimal: bool,
    delta: bool,
    follow: bool,
    lines: usize,
    items: VecDeque<Message>,
    dropped: u64,
    sequence: u64,
    token: u64,
    busy: bool,
    attached: bool,
    step_port: Option<Port>,
    step_events: Vec<[u8; 3]>,
    detach_first: bool,
    ready: bool,
    paused: bool,
    lost: bool,
    last: Option<Instant>,
}
impl Default for Journal {
    fn default() -> Self {
        Self {
            panel: Default::default(),
            filter: Filter::default(),
            port: Default::default(),
            enabled: true,
            decimal: false,
            delta: false,
            follow: true,
            lines: 200,
            items: VecDeque::new(),
            dropped: 0,
            sequence: 0,
            token: 0,
            busy: false,
            attached: false,
            step_port: None,
            step_events: vec![],
            detach_first: false,
            ready: false,
            paused: false,
            lost: false,
            last: None,
        }
    }
}
impl Journal {
    pub(super) fn filter(&mut self, a: &Value) -> Result<(), String> {
        if !self.panel.visible {
            return Err(crate::tr("Журнал MIDI закрыт").into());
        }
        let filter = serde_json::from_value::<Filter>(a.clone())
            .map_err(|_| crate::tr("Параметр журнала"))?;
        if !(-1..=15).contains(&filter.channel) || (filter.channel_free() && filter.channel != -1) {
            return Err(crate::tr("Для системных событий выберите все каналы").into());
        }
        self.filter = filter;
        Ok(())
    }
    fn selected(&self) -> impl Iterator<Item = &Message> {
        self.items.iter().filter(|item| self.filter.accepts(item))
    }
    pub(super) fn configure(&mut self, a: &Value, s: &State) -> Result<(), String> {
        let port = serde_json::from_value::<Port>(a.clone()).map_err(|_| crate::tr("Порт MIDI"))?;
        if port.caption(s).is_none() {
            return Err(crate::tr("Порт не найден").into());
        }
        let flag = |name: &str| a[name].as_bool().ok_or(crate::tr("Параметр журнала"));
        let (visible, enabled, decimal, delta, follow) = (
            flag("visible")?,
            flag("enabled")?,
            flag("decimal")?,
            flag("delta")?,
            flag("follow")?,
        );
        let lines = a["lines"]
            .as_u64()
            .filter(|n| (20..=2000).contains(n))
            .ok_or(crate::tr("Размер журнала"))?;
        if port != self.port || self.lost {
            self.select(port)
        }
        self.panel.visible = visible;
        self.enabled = enabled;
        self.decimal = decimal;
        self.delta = delta;
        self.follow = follow;
        self.resize(lines as usize);
        Ok(())
    }
    fn select(&mut self, port: Port) {
        self.port = port;
        self.lost = false;
        self.ready = false;
        self.clear();
    }
    fn resize(&mut self, n: usize) {
        self.lines = n;
        self.items.drain(..self.items.len().saturating_sub(n));
    }
    pub(super) fn clear(&mut self) {
        self.items.clear();
        self.dropped = 0;
        self.token += 1;
        self.last = None;
    }
    pub(super) fn status(&self) -> Value {
        let mut v = self.panel.status();
        v["port"] = json!(self.port);
        v["lines"] = json!(self.lines);
        v["count"] = json!(self.items.len());
        v["shown"] = json!(self.selected().count());
        v["kind"] = json!(self.filter.kind);
        v["midi_channel"] = json!(self.filter.channel);
        v["enabled"] = json!(self.enabled);
        v["decimal"] = json!(self.decimal);
        v["delta"] = json!(self.delta);
        v["follow"] = json!(self.follow);
        v["lost"] = json!(self.lost);
        v["paused"] = json!(self.paused);
        v["ready"] = json!(self.ready && self.panel.visible && self.enabled && !self.paused);
        v["sequence"] = json!(self.sequence);
        v["dropped"] = json!(self.dropped);
        v
    }
    pub(super) fn events(&self) -> Result<Value, String> {
        if !self.panel.visible {
            return Err(crate::tr("Журнал MIDI закрыт").into());
        }
        Ok(
            json!({"port":self.port,"sequence":self.sequence,"events":self.items,"dropped":self.dropped}),
        )
    }
    // The host has one native parser per port. Lend it to the stopped
    // step editor only while this panel is hidden. Always detach first:
    // a report queued for the tracer must never become a note edit.
    pub(super) fn steps(
        &mut self,
        route: Option<&str>,
    ) -> Result<Option<Vec<[u8; 3]>>, &'static str> {
        if self.step_port.as_ref().map(|p| p.route.as_str()) != route {
            self.token += 1;
            self.step_port = route.map(|route| Port {
                route: route.to_owned(),
                input: true,
                channel: 0,
            });
            self.step_events.clear();
            self.detach_first = self.attached || self.busy;
            self.ready = false;
            self.lost = false;
            self.last = None;
        }
        if self.step_port.is_some() && self.lost {
            return Err(crate::tr("Вход MIDI потерян или переполнен"));
        }
        Ok((self.step_port.is_some() && self.ready).then(|| std::mem::take(&mut self.step_events)))
    }
    pub(super) fn sync(
        &mut self,
        cx: &mut Context<Live>,
        s: Option<&State>,
        closing: bool,
        tx: &SyncSender<Action>,
    ) {
        self.panel.sync(cx, s, closing);
        self.paused = s.is_none_or(|s| s.punch.is_some() || s.snap.session.transport.exporting());
        if s.is_none() || closing {
            self.attached = false;
            self.busy = false;
            self.ready = false;
            return;
        }
        if self.busy {
            return;
        }
        if self.detach_first {
            if tx.try_send(Action::Trace(self.token, Value::Null)).is_ok() {
                self.busy = true;
                self.detach_first = false;
                self.attached = false;
            }
            return;
        }
        if (self.step_port.is_some() || self.panel.visible && self.enabled)
            && !self.paused
            && !self.lost
        {
            if self
                .last
                .is_some_and(|last| last.elapsed() < Duration::from_millis(55))
            {
                return;
            }
            if tx
                .try_send(Action::Trace(
                    self.token,
                    json!(self.step_port.as_ref().unwrap_or(&self.port)),
                ))
                .is_ok()
            {
                self.busy = true;
                self.attached = true;
                self.last = Some(Instant::now())
            }
        } else if self.attached && tx.try_send(Action::Trace(self.token, Value::Null)).is_ok() {
            self.attached = false;
            self.ready = false;
            self.busy = true;
            self.last = None;
        }
    }
    pub(super) fn receive(&mut self, token: u64, a: Value) -> bool {
        self.busy = false;
        if token != self.token {
            return false;
        }
        let was = self.ready;
        self.ready = false;
        if a.is_null() || a["paused"] == true {
            return was;
        }
        let Ok(report) = serde_json::from_value::<Report>(a) else {
            self.lost = true;
            return true;
        };
        self.ready = true;
        if self.step_port.is_some() {
            if report.dropped > 0 {
                self.lost = true;
                return true;
            }
            for Message(_, _, bytes) in report.events.into_iter().filter(|m| m.1 == 3) {
                if let Ok(msg) = <[u8; 3]>::try_from(bytes)
                    && matches!(msg[0] & 0xf0, 0x80 | 0x90)
                {
                    self.step_events.push(msg);
                }
            }
            return !was || !self.step_events.is_empty();
        }
        self.sequence += report.events.len() as u64;
        self.dropped += report.dropped;
        let change = !was || report.dropped > 0 || !report.events.is_empty();
        self.items.extend(report.events);
        self.resize(self.lines);
        change
    }
}
impl Message {
    // Keep wrapping independent of frame updates. Long SysEx can span
    // many rows, so format only the visible page, including its offsets.
    const COLUMNS: usize = 16;
    fn rows(&self) -> usize {
        if self.2.first() == Some(&0xf0) {
            1 + self.2.len().div_ceil(Self::COLUMNS)
        } else {
            1
        }
    }
    fn line(&self, line: usize, decimal: bool, previous: Option<&Message>) -> String {
        if line == 0 {
            return self.format(decimal, previous);
        }
        let at = (line - 1) * Self::COLUMNS;
        let mut row = format!("{at:03}  ");
        for byte in self.2.iter().skip(at).take(Self::COLUMNS) {
            use std::fmt::Write;
            if decimal {
                let _ = write!(row, " {byte:3}");
            } else {
                let _ = write!(row, " {byte:02x}");
            }
        }
        row
    }
    fn format(&self, decimal: bool, previous: Option<&Message>) -> String {
        let stamp = previous.map_or_else(
            || self.0.to_string(),
            |e| format!("{:+}", self.0.saturating_sub(e.0)),
        );
        let Some((&status, data)) = self.2.split_first() else {
            return String::new();
        };
        if status == 0xf0 {
            let size = self.1;
            return if self.2.len() as u64 == size {
                crate::i18n::message(
                    "{stamp:>12}   SysEx · {size} Б",
                    &[format_args!("{stamp:>12}"), format_args!("{size}")],
                )
            } else {
                crate::i18n::message(
                    "{stamp:>12}   SysEx · первые {} из {size} Б",
                    &[
                        format_args!("{stamp:>12}"),
                        format_args!("{}", self.2.len()),
                        format_args!("{size}"),
                    ],
                )
            };
        }
        let kind = match status {
            0x80..=0x8f => "NoteOff",
            0x90..=0x9f if data.get(1) == Some(&0) => "NoteOff",
            0x90..=0x9f => "NoteOn",
            0xa0..=0xaf => "PolyPressure",
            0xb0..=0xbf => "Controller",
            0xc0..=0xcf => "Program",
            0xd0..=0xdf => "Pressure",
            0xe0..=0xef => "PitchBend",
            0xf1 => "MTC",
            0xf2 => "Song position",
            0xf8 => "Clock",
            0xfa => "Start",
            0xfb => "Continue",
            0xfc => "Stop",
            0xfe => "Active sensing",
            0xff => "Reset",
            _ => "System",
        };
        let ch = if status < 0xf0 {
            format!("chn {:>2}", 1 + (status & 15))
        } else {
            format!("  {status:02x}  ")
        };
        let mut values = data
            .iter()
            .map(|n| {
                if decimal {
                    format!("{n:3}")
                } else {
                    format!("{n:02x}")
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if self.1 > self.2.len() as u64 {
            values.push_str(&crate::i18n::message(
                " … ({} Б)",
                &[format_args!("{}", self.1)],
            ))
        }
        format!("{stamp:>12}   {kind:>14}  {ch}  {values}")
    }
}

pub(super) struct Tracer {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    first: usize,
    picker: Option<usize>,
}
impl auxiliary::Companion for Tracer {
    const TITLE: &'static str = "Radour · Журнал MIDI-событий";
    const MIN: (f32, f32) = (516., 206.);
    const OFFSET_Y: f32 = 77.;
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.midi_log.panel
    }
    fn initial(_: &State) -> (f32, f32) {
        (536., 318.)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            first: 0,
            picker: None,
        }
    }
}
fn field_button(ui: Chrome, name: impl Into<SharedString>, on: bool) -> Div {
    ui.control(name, on).truncate().text_size(px(11.))
}
impl Tracer {
    fn update(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Journal)) {
        let _ = self.owner.update(cx, |v, cx| {
            edit(&mut v.midi_log);
            cx.notify()
        });
    }
    fn contents(&mut self, ui: Chrome, cx: &Context<Self>, s: &State, j: &Journal, h: f32) -> Div {
        let visible = ((h - 106.) / 15.).floor().max(1.) as usize;
        let (shown, total) = j
            .selected()
            .fold((0usize, 0usize), |(n, rows), m| (n + 1, rows + m.rows()));
        let cap = total.saturating_sub(visible);
        let first = if j.follow { cap } else { self.first.min(cap) };
        self.first = first;
        let mut lines = stack()
            .w_full()
            .flex_1()
            .bg(rgb(ui.base))
            .overflow_hidden()
            .px(px(6.))
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                v.first = if d > 0. {
                    first.saturating_sub(3)
                } else {
                    (first + 3).min(cap)
                };
                v.update(cx, |j| j.follow = v.first == cap);
                cx.notify();
            }));
        let mut previous = None;
        let mut start = 0;
        for item in j.selected() {
            if start >= first + visible {
                break;
            }
            let end = start + item.rows();
            for index in start.max(first)..end.min(first + visible) {
                lines = lines.child(
                    label(item.line(index - start, j.decimal, previous), ui.text)
                        .h(px(15.))
                        .flex_none()
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .font_family("DejaVu Sans Mono")
                        .whitespace_nowrap(),
                );
            }
            if j.delta {
                previous = Some(item);
            }
            start = end;
        }
        let status = if j.lost {
            crate::tr("Порт потерян").into()
        } else if j.paused {
            crate::tr("Пауза").into()
        } else if j.dropped > 0 {
            crate::i18n::message("Потеряно {}", &[format_args!("{}", j.dropped)])
        } else if shown != j.items.len() {
            crate::i18n::message(
                "Показано {shown} из {}",
                &[format_args!("{shown}"), format_args!("{}", j.items.len())],
            )
        } else {
            crate::i18n::message("События · {shown}", &[format_args!("{shown}")])
        };
        let title = ui
            .bar(23.)
            .child(ui.title(crate::tr("Журнал MIDI-событий")))
            .child(label(status, if j.lost { ui.alert() } else { ui.sub }).text_size(px(11.)))
            .child(ui.close());
        let mut footer = pack()
            .h(px(23.))
            .w_full()
            .items_center()
            .child(label(crate::tr("Строк"), ui.text).text_size(px(11.)))
            .child(
                field_button(ui, j.lines.to_string(), false)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            v.update(cx, |j| {
                                j.resize(match j.lines {
                                    0..100 => 100,
                                    100..200 => 200,
                                    200..500 => 500,
                                    500..1000 => 1000,
                                    1000..2000 => 2000,
                                    _ => 20,
                                })
                            })
                        }),
                    )
                    .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                        let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                        v.update(cx, |j| {
                            j.resize(if d > 0. {
                                (j.lines + 20).min(2000)
                            } else {
                                j.lines.saturating_sub(20).max(20)
                            })
                        })
                    })),
            );
        for (i, (name, active)) in [
            (crate::tr("Разница во времени"), j.delta),
            (crate::tr("Десятичный"), j.decimal),
            (crate::tr("Включено"), j.enabled),
            (crate::tr("Автопрокрутка"), j.follow),
        ]
        .into_iter()
        .enumerate()
        {
            footer = footer.child(field_button(ui, name, active).flex_grow(1.).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    v.update(cx, |j| match i {
                        0 => j.delta = !j.delta,
                        1 => j.decimal = !j.decimal,
                        2 => j.enabled = !j.enabled,
                        _ => j.follow = !j.follow,
                    })
                }),
            ));
        }
        let selector = |channel: bool, text: String, active: bool, width: f32| {
            field_button(ui, text, active)
                .w(px(width))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        v.update(cx, |j| j.filter.step(channel, false));
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, _, _, cx| {
                        v.update(cx, |j| j.filter.step(channel, true));
                    }),
                )
        };
        let channel = match j.filter.channel {
            -1 => crate::tr("Все каналы").to_string(),
            n => crate::i18n::message("Канал {}", &[format_args!("{}", n + 1)]),
        };
        let ports = Port::all(s);
        let here = ports.iter().position(|p| p == &j.port).unwrap_or(0);
        let mut panel = stack()
            .size_full()
            .relative()
            .px(px(8.))
            .py(px(2.))
            .gap(px(2.))
            .child(title)
            .child(
                pack()
                    .items_center()
                    .h(px(23.))
                    .w_full()
                    .child(label(crate::tr("Порт"), ui.text).text_size(px(12.)))
                    .child(
                        field_button(
                            ui,
                            format!(
                                "{}    ▾",
                                j.port
                                    .caption(s)
                                    .unwrap_or_else(|| crate::tr("Выберите порт").into())
                            ),
                            self.picker.is_some(),
                        )
                        .flex_1()
                        .text_left()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                v.picker = if v.picker.is_some() { None } else { Some(here) };
                                cx.notify()
                            }),
                        ),
                    )
                    .child(selector(
                        false,
                        j.filter.kind.label().into(),
                        j.filter.kind != Kind::All,
                        103.,
                    ))
                    .child(selector(true, channel, j.filter.channel != -1, 84.)),
            )
            .child(lines)
            .child(footer)
            .child(
                pack()
                    .h(px(23.))
                    .w_full()
                    .child(
                        field_button(ui, crate::tr("Очистить"), false)
                            .flex_1()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|v, _, _, cx| v.update(cx, Journal::clear)),
                            ),
                    )
                    .child(
                        label("◢", ui.sub)
                            .w(px(17.))
                            .text_right()
                            .on_mouse_down(MouseButton::Left, |_, w, _| {
                                w.start_window_resize(ResizeEdge::BottomRight)
                            }),
                    ),
            );
        if let Some(offset) = self.picker {
            let count = ((h - 56.) / 22.).floor() as usize;
            let cap = ports.len().saturating_sub(count);
            let first = offset.min(cap);
            let mut list = stack()
                .absolute()
                .left(px(46.))
                .right(px(10.))
                .top(px(49.))
                .bg(rgb(ui.raised))
                .shadow_lg()
                .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                    let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                    v.picker = Some(if d > 0. {
                        first.saturating_sub(1)
                    } else {
                        (first + 1).min(cap)
                    });
                    cx.notify()
                }));
            for p in ports.into_iter().skip(first).take(count) {
                list = list.child(
                    field_button(ui, p.caption(s).unwrap_or_default(), p == j.port)
                        .text_left()
                        .w_full()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.picker = None;
                                v.first = 0;
                                v.update(cx, |j| j.select(p.clone()));
                                cx.notify()
                            }),
                        ),
                );
            }
            panel = panel.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .child(list)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            v.picker = None;
                            cx.notify()
                        }),
                    ),
            );
        }
        panel
    }
}
impl Render for Tracer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(0x3e3e3e))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                match k.keystroke.key.as_str() {
                    "escape" if v.picker.take().is_none() => w.remove_window(),
                    "home" => {
                        v.first = 0;
                        v.update(cx, |j| j.follow = false)
                    }
                    "end" => v.update(cx, |j| j.follow = true),
                    "delete" => v.update(cx, Journal::clear),
                    "space" if !k.is_held => {
                        let _ = v.owner.update(cx, |l, cx| {
                            l.toggle();
                            cx.notify()
                        });
                    }
                    _ => (),
                }
                cx.notify()
            }));
        if let Some(owner) = self.owner.upgrade() {
            let v = owner.read(cx);
            if let Some(s) = v.state.as_ref() {
                let ui = Chrome::from_live(v);
                body = body
                    .bg(rgb(ui.panel))
                    .text_color(rgb(ui.text))
                    .child(self.contents(
                        ui,
                        cx,
                        s,
                        &v.midi_log,
                        f32::from(w.viewport_size().height),
                    ))
            }
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use super::{Filter, Kind, Message};
    #[test]
    fn trace_filters_do_not_confuse_system_and_channel_messages() {
        let messages: Vec<_> = [0x80, 0x90, 0xa0, 0xcb, 0xdf, 0xb0, 0xe5, 0xf0, 0xfe]
            .into_iter()
            .map(|n| Message(0, 1, vec![n]))
            .collect();
        let selected = |filter: Filter| {
            messages
                .iter()
                .filter(|m| filter.accepts(m))
                .map(|m| m.2[0])
                .collect::<Vec<_>>()
        };
        let mut f = Filter::default();
        assert_eq!(selected(f).len(), 9);
        f.step(true, false);
        assert_eq!(selected(f), [0x80, 0x90, 0xa0, 0xb0]);
        f.step(false, false);
        assert_eq!(selected(f), [0x80, 0x90]);
        f.choose(Kind::Pressure);
        assert_eq!(selected(f), [0xa0]);
        f.step(true, true);
        assert_eq!(selected(f), [0xa0, 0xdf]);
        f.step(true, true);
        assert_eq!(selected(f), [0xdf]);
        f.choose(Kind::Sysex);
        assert_eq!(f.channel, -1);
        assert_eq!(selected(f), [0xf0]);
        f.step(false, false);
        assert_eq!(selected(f), [0xfe]);
        f.step(false, false);
        assert_eq!(selected(f).len(), 9);
    }
    #[test]
    fn sysex_multiline_includes_boundaries_and_last_byte() {
        let mut data = vec![0xf0, 0x7d];
        data.extend(0..30);
        data.push(0xf7);
        let message = Message(55, 33, data);
        assert_eq!(message.rows(), 4);
        assert!(message.line(0, false, None).ends_with("33 Б"));
        assert!(message.line(1, false, None).starts_with("000   f0 7d 00"));
        assert!(message.line(2, false, None).starts_with("016   0e"));
        assert!(message.line(3, true, None).ends_with("247"));
    }
    #[test]
    fn hex_time_and_truncated_sysex() {
        let a = Message(98523, 3, vec![0x92, 60, 100]);
        assert!(a.format(false, None).ends_with("NoteOn  chn  3  3c 64"));
        let b = Message(98823, 3, vec![0x92, 60, 0]);
        let text = b.format(true, Some(&a));
        assert!(text.contains("+300") && text.contains("NoteOff") && text.contains("60   0"));
        let sysex = Message(1, 3700, vec![240, 1, 2, 3]);
        assert!(sysex.format(false, None).contains("3700 Б"));
    }
}
