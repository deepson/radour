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

pub(super) struct Journal {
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
    ready: bool,
    paused: bool,
    lost: bool,
    last: Option<Instant>,
}
impl Default for Journal {
    fn default() -> Self {
        Self {
            panel: Default::default(),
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
            ready: false,
            paused: false,
            lost: false,
            last: None,
        }
    }
}
impl Journal {
    pub(super) fn configure(&mut self, a: &Value, s: &State) -> Result<(), String> {
        let port = serde_json::from_value::<Port>(a.clone()).map_err(|_| "Порт MIDI")?;
        if port.caption(s).is_none() {
            return Err("Порт не найден".into());
        }
        let flag = |name: &str| a[name].as_bool().ok_or("Параметр журнала");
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
            .ok_or("Размер журнала")?;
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
            return Err("Журнал MIDI закрыт".into());
        }
        Ok(
            json!({"port":self.port,"sequence":self.sequence,"events":self.items,"dropped":self.dropped}),
        )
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
        if self.panel.visible && self.enabled && !self.paused && !self.lost {
            if self
                .last
                .is_some_and(|last| last.elapsed() < Duration::from_millis(55))
            {
                return;
            }
            if tx
                .try_send(Action::Trace(self.token, json!(self.port)))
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
        self.sequence += report.events.len() as u64;
        self.dropped += report.dropped;
        let change = !was || report.dropped > 0 || !report.events.is_empty();
        self.items.extend(report.events);
        self.resize(self.lines);
        change
    }
}
impl Message {
    fn format(&self, decimal: bool, previous: Option<&Message>) -> String {
        let stamp = previous.map_or_else(
            || self.0.to_string(),
            |e| format!("{:+}", self.0.saturating_sub(e.0)),
        );
        let Some((&status, data)) = self.2.split_first() else {
            return String::new();
        };
        let kind = match status {
            0x80..=0x8f => "NoteOff",
            0x90..=0x9f if data.get(1) == Some(&0) => "NoteOff",
            0x90..=0x9f => "NoteOn",
            0xa0..=0xaf => "PolyPressure",
            0xb0..=0xbf => "Controller",
            0xc0..=0xcf => "Program",
            0xd0..=0xdf => "Pressure",
            0xe0..=0xef => "PitchBend",
            0xf0 => "SysEx",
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
            values.push_str(&format!(" … ({} Б)", self.1))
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
        let cap = j.items.len().saturating_sub(visible);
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
        for (i, item) in j.items.iter().enumerate().skip(first).take(visible) {
            let previous = if j.delta && i > 0 {
                j.items.get(i - 1)
            } else {
                None
            };
            lines = lines.child(
                label(item.format(j.decimal, previous), ui.text)
                    .h(px(15.))
                    .flex_none()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .font_family("DejaVu Sans Mono")
                    .whitespace_nowrap(),
            );
        }
        let status = if j.lost {
            "Порт потерян".into()
        } else if j.paused {
            "Пауза".into()
        } else if j.dropped > 0 {
            format!("Потеряно {}", j.dropped)
        } else {
            format!("События · {}", j.items.len())
        };
        let title = ui
            .bar(23.)
            .child(ui.title("Журнал MIDI-событий"))
            .child(label(status, if j.lost { ui.alert() } else { ui.sub }).text_size(px(11.)))
            .child(ui.close());
        let mut footer = pack()
            .h(px(23.))
            .w_full()
            .items_center()
            .child(label("Строк", ui.text).text_size(px(11.)))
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
            ("Разница во времени", j.delta),
            ("Десятичный", j.decimal),
            ("Включено", j.enabled),
            ("Автопрокрутка", j.follow),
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
                    .child(label("Порт", ui.text).text_size(px(12.)))
                    .child(
                        field_button(
                            ui,
                            format!(
                                "{}    ▾",
                                j.port.caption(s).unwrap_or_else(|| "Выберите порт".into())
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
                    ),
            )
            .child(lines)
            .child(footer)
            .child(
                pack()
                    .h(px(23.))
                    .w_full()
                    .child(field_button(ui, "Очистить", false).flex_1().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| v.update(cx, Journal::clear)),
                    ))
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
    use super::Message;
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
