// SPDX-License-Identifier: GPL-3.0-or-later
//! Port of gtk2_ardour/{virtual_keyboard_window,pianokeyboard}.cc at
//! 22ed8656c2533e325322ff11831448e5123e0d4b. Copyright 2019 Robin Gareus,
//! 2007, 2008 Edward Tomasz Napierała. Key identity is deliberately separate
//! from the emitted note, so configuration changes never orphan a NoteOff.
use super::*;
use auxiliary::Chrome;
use serde::{Deserialize, Serialize};
const PORT: &str = "x-virtual-keyboard";
const TITLE: &str = "Виртуальная MIDI-клавиатура";
const KEYS: [&str; 18] = [
    "a", "w", "s", "e", "d", "f", "t", "g", "y", "h", "u", "j", "k", "o", "l", "p", ";", "'",
];
const RU: [&str; 18] = [
    "ф", "ц", "ы", "у", "в", "а", "е", "п", "н", "р", "г", "о", "л", "щ", "д", "з", "ж", "э",
];
const MOUSE: u16 = 18;
fn binding(k: &str) -> Option<usize> {
    KEYS.iter().zip(RU).position(|(&a, b)| a == k || b == k)
}
pub(super) fn caption(name: &str) -> String {
    match name {
        PORT => TITLE.into(),
        "Scene out" => crate::tr("Сцены MIDI · Scene out").into(),
        _ => name.into(),
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Settings {
    channel: u8,
    octave: i8,
    span: u8,
    velocity: u8,
    transpose: i8,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            channel: 1,
            octave: 4,
            span: 7,
            velocity: 100,
            transpose: 0,
        }
    }
}
impl Settings {
    fn first(self) -> u8 {
        ((self.octave + 1) * 12) as u8
    }
    fn range(self) -> (u8, u8) {
        let diff = match self.span {
            2 | 3 => 1,
            4 | 5 => 0,
            6 => -1,
            7 | 8 => -2,
            9 | 10 => -3,
            _ => -4,
        };
        let center = (self.octave + diff).max(0) as u8 * 12;
        let width = self.span * 12;
        let end = (u16::from(center) + u16::from(width)).min(127) as u8;
        let start = if end == 127 {
            end.saturating_sub(width)
        } else if self.span > 5 {
            center.saturating_sub(3)
        } else {
            center
        };
        (start, end)
    }
    fn valid(self) -> bool {
        (1..=16).contains(&self.channel)
            && (-1..=7).contains(&self.octave)
            && (2..=11).contains(&self.span)
            && (1..=127).contains(&self.velocity)
            && (-12..=12).contains(&self.transpose)
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Drag {
    #[default]
    None,
    Note,
    Controller(u8, bool),
}
#[derive(Clone, Copy)]
struct Held {
    source: u16,
    key: u8,
    note: u8,
}
pub(super) struct Player {
    pub panel: auxiliary::Panel<Piano>,
    settings: Settings,
    held: Vec<Held>,
    queue: Vec<[u8; 3]>,
    paused: bool,
    cc: [u8; 128],
    knobs: [u8; 4],
    bend: u16,
    error: bool,
    drag: Drag,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            panel: Default::default(),
            settings: Default::default(),
            held: vec![],
            queue: vec![],
            paused: false,
            cc: [0; 128],
            knobs: [7, 8, 91, 93],
            bend: 8192,
            error: false,
            drag: Drag::None,
        }
    }
}
impl Player {
    fn emit(&mut self, code: u8, a: u8, b: u8) {
        self.queue.push([code | (self.settings.channel - 1), a, b])
    }
    fn release(&mut self, source: u16) {
        if let Some(i) = self.held.iter().position(|k| k.source == source) {
            let h = self.held.swap_remove(i);
            if !self.held.iter().any(|k| k.note == h.note) {
                self.emit(0x80, h.note, 0)
            }
        }
    }
    fn press(&mut self, source: u16, key: u8, velocity: u8) {
        if velocity == 0 {
            self.release(source);
            return;
        }
        if self.paused || self.held.iter().any(|k| k.source == source && k.key == key) {
            return;
        }
        self.release(source);
        let note = i16::from(key) + i16::from(self.settings.transpose);
        if !(0..=127).contains(&note) || self.held.len() >= 64 {
            return;
        }
        let note = note as u8;
        if !self.held.iter().any(|k| k.note == note) {
            self.emit(0x90, note, velocity)
        }
        self.held.push(Held { source, key, note })
    }
    fn control(&mut self, n: u8, value: u16) {
        if n == 128 {
            if self.bend == value {
                return;
            }
            self.bend = value;
            self.emit(0xe0, (value & 127) as u8, (value >> 7) as u8)
        } else {
            self.cc[n as usize] = value as u8;
            self.emit(0xb0, n, value as u8);
            if matches!(n, 120 | 123) {
                self.held.clear()
            }
            if n == 121 {
                self.cc = [0; 128];
                self.bend = 8192;
            }
        }
    }
    fn release_mouse(&mut self) {
        if self.drag == Drag::Controller(128, true) {
            self.control(128, 8192)
        }
        self.drag = Drag::None;
        self.release(MOUSE)
    }
    pub(super) fn release_all(&mut self, panic: bool) {
        self.drag = Drag::None;
        while let Some(h) = self.held.last() {
            self.release(h.source)
        }
        self.control(128, 8192);
        if panic || self.cc[64] >= 64 {
            self.control(64, 0)
        }
        if panic {
            self.control(123, 0);
            self.control(121, 0)
        }
    }
    fn configure(&mut self, config: Settings) {
        if self.settings.channel != config.channel {
            self.release_all(false);
            self.cc = [0; 128]
        }
        self.settings = config
    }
    pub(super) fn failed(&mut self) {
        // Attempt a single all-notes-off after a partial engine write.
        self.queue.clear();
        if !self.error {
            self.release_all(true)
        }
        self.error = true;
    }
    pub(super) fn send(&mut self, tx: &SyncSender<Action>) {
        if self.queue.is_empty() {
            return;
        }
        if self.queue.len() > 128 {
            // A blocked engine must never accumulate an unbounded note queue.
            self.queue.clear();
            self.release_all(true);
            self.error = true;
        }
        if let Err(e) = tx.try_send(Action::Keyboard(std::mem::take(&mut self.queue)))
            && let mpsc::TrySendError::Full(Action::Keyboard(batch)) = e
        {
            self.queue = batch
        }
    }
    pub(super) fn sync(
        &mut self,
        cx: &mut Context<Live>,
        s: Option<&State>,
        closing: bool,
        tx: &SyncSender<Action>,
    ) {
        self.panel.sync(cx, s, closing);
        let paused = s.is_none_or(|s| {
            s.snap.session.transport.exporting() || (s.punch.is_some() && s.midi_take.is_none())
        });
        if !self.panel.visible || (!self.paused && paused) || closing {
            self.release_all(false);
        }
        self.paused = paused;
        if s.is_none() || closing {
            self.queue.clear();
            return;
        }
        self.send(tx)
    }
    pub(super) fn status(&self, s: Option<&State>) -> Value {
        let mut v = self.panel.status();
        v["links"] = json!(
            s.into_iter()
                .flat_map(|s| &s.music.console)
                .flat_map(|r| r
                    .midi_external_in
                    .iter()
                    .filter(|(_, name)| name == PORT)
                    .map(move |(ch, _)| (&r.id, *ch)))
                .collect::<Vec<_>>()
        );
        v["settings"] = json!(self.settings);
        v["notes"] = json!(
            self.held
                .iter()
                .map(|k| k.note)
                .collect::<std::collections::BTreeSet<_>>()
        );
        v["paused"] = json!(self.paused);
        v["error"] = json!(self.error);
        v["port"] = json!(PORT);
        v["pitch"] = json!(self.bend);
        v["cc"] = json!(self.knobs.map(|n| [n, self.cc[n as usize]]));
        v
    }
    pub(super) fn command(
        &mut self,
        id: &str,
        a: &Value,
        s: &State,
        tx: &SyncSender<Action>,
    ) -> Result<(), String> {
        if id == "workspace.keyboard" {
            let config: Settings =
                serde_json::from_value(a.clone()).map_err(|_| crate::tr("Параметры клавиатуры"))?;
            if !config.valid() {
                return Err(crate::tr("Параметры клавиатуры").into());
            }
            let visible = a["visible"].as_bool().ok_or(crate::tr("Видимость"))?;
            if !visible {
                self.release_all(false)
            }
            self.configure(config);
            self.panel.visible = visible;
        } else {
            if !self.panel.visible
                || self.paused
                || (s.punch.is_some() && s.midi_take.is_none())
                || s.snap.session.transport.exporting()
            {
                return Err(crate::tr("Для игры откройте клавиатуру вне записи и экспорта").into());
            }
            let arg = |k: &str, upper: u64| {
                a[k].as_u64()
                    .filter(|v| *v <= upper)
                    .ok_or(crate::tr("Диапазон MIDI"))
            };
            self.error = false;
            match id {
                "workspace.key" => {
                    let key = arg("note", 127)? as u8;
                    let vel = arg("velocity", 127)? as u8;
                    if vel != 0
                        && (!(0..=127).contains(&(key as i16 + self.settings.transpose as i16))
                            || self.held.len() >= 64)
                    {
                        return Err(crate::tr("Нота недоступна").into());
                    }
                    self.press(128 + key as u16, key, vel)
                }
                "workspace.key_control" => {
                    let n = arg("controller", 128)? as u8;
                    let v = arg("value", if n == 128 { 16383 } else { 127 })? as u16;
                    self.control(n, v)
                }
                _ => self.release_all(true),
            }
        }
        self.send(tx);
        Ok(())
    }
}

struct Key {
    note: u8,
    x: f32,
    w: f32,
    h: f32,
    dark: bool,
}
fn geometry(p: Settings, width: f32, height: f32) -> Vec<Key> {
    let (lo, hi) = p.range();
    let sharp = |n: u8| matches!(n % 12, 1 | 3 | 6 | 8 | 10);
    let step = width / (lo..=hi).filter(|n| !sharp(*n)).count() as f32;
    let mut keys = Vec::new();
    let mut left = 0.;
    for note in lo..=hi {
        let dark = sharp(note);
        let (x, w, h) = if dark {
            (left - step * 0.32, step * 0.64, height * 0.665)
        } else {
            left += step;
            (left - step, step, height)
        };
        keys.push(Key {
            note,
            x,
            w,
            h,
            dark,
        });
    }
    keys.sort_by_key(|k| k.dark);
    keys
}
fn touch(p: Settings, w: f32, h: f32, x: f32, y: f32) -> Option<(u8, u8)> {
    if x < 0. || x >= w || y < 0. || y >= h {
        return None;
    }
    geometry(p, w, h)
        .into_iter()
        .rev()
        .find(|k| x >= k.x && x < k.x + k.w && y < k.h)
        .map(|k| (k.note, (1. + 126. * y / k.h).clamp(1., 127.) as u8))
}

pub(super) struct Piano {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    route: Option<String>,
    popup: Option<Setting>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Channel,
    Octave,
    Span,
    Velocity,
    Transpose,
    Knob(usize),
}
impl Player {
    fn number(&self, id: Setting) -> i16 {
        let p = self.settings;
        match id {
            Setting::Channel => p.channel as i16,
            Setting::Octave => p.octave as i16,
            Setting::Span => p.span as i16,
            Setting::Velocity => p.velocity as i16,
            Setting::Transpose => p.transpose as i16,
            Setting::Knob(i) => self.knobs[i] as i16,
        }
    }
    fn value(&mut self, id: Setting, v: i16) {
        let mut p = self.settings;
        match id {
            Setting::Channel => p.channel = v.clamp(1, 16) as u8,
            Setting::Octave => p.octave = v.clamp(-1, 7) as i8,
            Setting::Span => p.span = v.clamp(2, 11) as u8,
            Setting::Velocity => p.velocity = v.clamp(1, 127) as u8,
            Setting::Transpose => p.transpose = v.clamp(-12, 12) as i8,
            Setting::Knob(i) => {
                self.knobs[i] = if v == 32 {
                    if self.knobs[i] > 32 { 31 } else { 33 }
                } else {
                    v.clamp(2, 119) as u8
                }
            }
        }
        self.configure(p)
    }
    fn pointer(&mut self, w: &Window, point: Point<Pixels>) {
        let x = f32::from(point.x);
        let y = f32::from(point.y);
        match self.drag {
            Drag::Note => {
                let vw = f32::from(w.viewport_size().width);
                let vh = f32::from(w.viewport_size().height);
                if let Some((note, v)) = touch(self.settings, vw - 12., vh - 83., x - 6., y - 77.) {
                    self.press(MOUSE, note, v)
                } else {
                    self.release(MOUSE)
                }
            }
            Drag::Controller(n, slider) => {
                let t = if slider {
                    (72. - y) / 44.
                } else {
                    (52. - y) / 24.
                };
                let max = if n == 128 { 16383. } else { 127. };
                self.control(n, (max * t.clamp(0., 1.)).round() as u16);
            }
            Drag::None => (),
        }
    }
    fn key(&mut self, k: &str, down: bool) {
        if let Some(i) = binding(k) {
            if down {
                self.press(
                    i as u16,
                    self.settings.first() + i as u8,
                    self.settings.velocity,
                )
            } else {
                self.release(i as u16)
            }
        } else if matches!(k, "f1" | "f2" | "f3" | "f4" | "down" | "up") {
            self.control(
                128,
                if !down {
                    8192
                } else {
                    match k {
                        "down" | "f1" => 0,
                        "f2" => 4096,
                        "f3" => 12288,
                        _ => 16383,
                    }
                },
            )
        } else if down {
            match k {
                "left" | "right" => self.value(
                    Setting::Octave,
                    self.settings.octave as i16 + if k == "left" { -1 } else { 1 },
                ),
                "f5" => self.settings.velocity = 32,
                "f6" => self.settings.velocity = 64,
                "f7" => self.settings.velocity = 96,
                "f8" => self.settings.velocity = 127,
                _ => (),
            }
        }
    }
}
impl auxiliary::Companion for Piano {
    const TITLE: &'static str = "Radour · Виртуальная MIDI-клавиатура";
    const MIN: (f32, f32) = (592., 132.);
    const OFFSET_Y: f32 = -211.;
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.keys.panel
    }
    fn initial(_: &State) -> (f32, f32) {
        (620., 140.)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            route: None,
            popup: None,
        }
    }
    fn deactivate(&mut self, cx: &mut Context<Self>) {
        self.popup = None;
        self.edit(cx, |p| p.release_all(false))
    }
}
fn key_button(ui: Chrome, title: impl Into<SharedString>, active: bool) -> Div {
    ui.control(title, active)
        .flex_none()
        .text_size(px(11.))
        .h(px(20.))
        .line_height(px(18.))
        .truncate()
}
impl Piano {
    fn edit(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Player)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                action(&mut v.keys);
                v.keys.send(&v.tx);
                cx.notify();
            }
        });
    }
    fn routes(&self, cx: &Context<Self>, v: &Live, s: &State) -> Div {
        let channels: Vec<_> = s
            .music
            .console
            .iter()
            .filter(|r| r.midi_inputs > 0)
            .collect();
        let id = self.route.as_deref().unwrap_or(&v.selected);
        let ui = Chrome::from_live(v);
        let mut header = ui.bar(24.);
        let p = &v.keys;
        let title = if p.paused {
            crate::tr("Клавиатура · пауза")
        } else if p.error {
            crate::tr("Ошибка MIDI")
        } else {
            TITLE
        };
        header = header.child(ui.title(title));
        if !channels.is_empty() {
            let i = channels.iter().position(|r| r.id == id).unwrap_or(0);
            let current = channels[i];
            let next = channels[(i + 1) % channels.len()].id.clone();
            let prev = channels[(i + channels.len() - 1) % channels.len()]
                .id
                .clone();
            let link = current
                .midi_external_in
                .iter()
                .any(|(n, name)| *n == 0 && name == PORT);
            let id = current.id.clone();
            let id2 = current.id.clone();
            let in_on = current.monitor & 1 != 0;
            let choice = current.monitor ^ 1;
            let arm = current.id.clone();
            let armed = v.armed_for(&arm);
            header=header.child(key_button(ui,if armed{"● MIDI"}else{"○ MIDI"},armed)
                .text_color(rgb(if armed{ui.alert()}else{ui.text}))
                .on_mouse_down(MouseButton::Left,cx.listener(move|v,_,_,cx|{
                    let _=v.owner.update(cx,|l,cx|{
                        l.toggle_member(&arm);
                        cx.notify()
                    });
                }))).child(key_button(ui,"‹",false).on_mouse_down(MouseButton::Left,cx.listener(move|v,_,_,cx|{v.route=Some(prev.clone());cx.notify()})))
                .child(label(current.name.clone(),ui.text).w(px(90.)).text_center().text_size(px(11.)).truncate())
                .child(key_button(ui,"›",false).on_mouse_down(MouseButton::Left,cx.listener(move|v,_,_,cx|{v.route=Some(next.clone());cx.notify()})))
                .child(key_button(ui,if link{crate::tr("Подключено")}else{crate::tr("Подключить")},link).on_mouse_down(MouseButton::Left,cx.listener(move|v,_,_,cx|{
                    let _=v.owner.update(cx,|l,cx|{
                        l.keys.release_all(false);l.keys.send(&l.tx);
                        l.send(Action::Console(json!({"op":"console.keyboard_link","route":id,"channel":0,"enabled":!link})));cx.notify()
                    });
                })))
                .child(key_button(ui,crate::tr("Вход"),in_on).on_mouse_down(MouseButton::Left,cx.listener(move|v,_,_,cx|{
                    let _=v.owner.update(cx,|l,cx|{l.send(Action::Console(json!({"op":"console.monitor","route":id2,"scope":"single","choice":choice,"routes":[]})));cx.notify()});
                })));
        } else {
            header = header.child(label(crate::tr("Нет входов MIDI"), ui.sub).text_size(px(11.)))
        }
        header
            .child(
                key_button(ui, crate::tr("Журнал"), v.midi_log.panel.visible).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, _, _, cx| {
                        let _ = v.owner.update(cx, |l, cx| {
                            l.midi_log.panel.visible = !l.midi_log.panel.visible;
                            cx.notify()
                        });
                    }),
                ),
            )
            .child(ui.close())
    }
    fn controls(&self, ui: Chrome, cx: &Context<Self>, p: &Player) -> Div {
        let mut row = pack()
            .w_full()
            .h(px(53.))
            .items_center()
            .px(px(5.))
            .flex_none();
        let start = |n, slider| {
            cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                v.edit(cx, |p| {
                    if !p.paused {
                        p.drag = Drag::Controller(n, slider);
                        p.pointer(w, e.position)
                    }
                })
            })
        };
        let field = |id: Setting| {
            key_button(ui, format!("{} ▾", p.number(id)), self.popup == Some(id))
                .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                    let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                    if d != 0. {
                        v.edit(cx, |p| {
                            p.value(id, p.number(id) + if d > 0. { 1 } else { -1 })
                        })
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        v.popup = if v.popup == Some(id) { None } else { Some(id) };
                        cx.notify()
                    }),
                )
        };
        let widget = |id: Setting, title: &'static str, w: f32| {
            stack()
                .w(px(w))
                .flex_none()
                .items_center()
                .gap(px(4.))
                .child(field(id))
                .child(label(title, ui.text).text_size(px(11.)))
        };
        row = row.child(widget(Setting::Channel, crate::tr("Канал"), 43.));
        for (n, t) in [(128, p.bend as f32 / 16383.), (1, p.cc[1] as f32 / 127.)] {
            row = row.child(
                div()
                    .flex_none()
                    .relative()
                    .w(px(15.))
                    .h(px(44.))
                    .rounded(px(3.))
                    .bg(rgb(if ui.classic { 0x1e1f1f } else { ui.button }))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .w_full()
                            .h(px(2. + 42. * t))
                            .bg(shade(0xe4e4e4, 0x959595))
                            .when(!ui.classic, |b| b.bg(rgb(ui.accent))),
                    )
                    .on_mouse_down(MouseButton::Left, start(n, true)),
            );
        }
        for (i, n) in p.knobs.iter().copied().enumerate() {
            let t = p.cc[n as usize] as f32 / 127.;
            let a = (t - 0.5) * 4.7;
            let knob = div()
                .flex_none()
                .relative()
                .rounded_full()
                .size(px(22.))
                .border_2()
                .border_color(rgb(0x5e83aa))
                .bg(shade(0x777777, 0x303030))
                .when(!ui.classic, |b| {
                    b.bg(rgb(ui.button)).border_color(rgb(ui.accent))
                })
                .child(
                    div()
                        .absolute()
                        .rounded_full()
                        .size(px(3.))
                        .left(px(7.5 + 6.6 * a.sin()))
                        .top(px(7.5 - 6.6 * a.cos()))
                        .bg(rgb(ui.text)),
                )
                .on_mouse_down(MouseButton::Left, start(n, false))
                .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                    let dy = f32::from(e.delta.pixel_delta(px(28.)).y);
                    v.edit(cx, |p| {
                        if !p.paused && dy != 0. {
                            p.control(
                                n,
                                (p.cc[n as usize] as i16 + if dy > 0. { 1 } else { -1 })
                                    .clamp(0, 127) as u16,
                            );
                        }
                    })
                }));
            row = row.child(
                stack()
                    .w(px(38.))
                    .flex_none()
                    .gap(px(2.))
                    .items_center()
                    .child(knob)
                    .child(field(Setting::Knob(i)).text_size(px(10.))),
            );
        }
        row.child(widget(Setting::Octave, crate::tr("Октава"), 49.))
            .child(widget(Setting::Span, crate::tr("Диапазон"), 61.))
            .child(widget(Setting::Velocity, crate::tr("Сила нажатия"), 85.))
            .child(widget(Setting::Transpose, crate::tr("Транспонир."), 78.))
            .child(div().flex_1())
            .child(key_button(ui, crate::tr("Паника"), false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.edit(cx, |p| p.release_all(true))),
            ))
    }

    fn menu(&self, ui: Chrome, cx: &Context<Self>, p: &Player, id: Setting) -> Div {
        let values: Vec<i16> = match id {
            Setting::Channel => (1..=16).collect(),
            Setting::Octave => (-1..=7).collect(),
            Setting::Span => (2..=11).collect(),
            Setting::Transpose => (-12..=12).collect(),
            Setting::Velocity => vec![8, 32, 64, 82, 96, 100, 127],
            Setting::Knob(_) => vec![
                2, 3, 4, 5, 7, 8, 10, 11, 12, 13, 16, 17, 18, 19, 64, 65, 66, 67, 68, 69, 71, 72,
                73, 74, 91, 92, 93, 94, 95,
            ],
        };
        let mut menu = stack()
            .p_1()
            .gap(px(2.))
            .bg(rgb(ui.panel))
            .border_1()
            .border_color(rgb(ui.edge))
            .shadow_lg();
        for group in values.chunks(10) {
            let mut r = pack();
            for &x in group {
                r = r.child(
                    key_button(ui, x.to_string(), x == p.number(id))
                        .w(px(37.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.popup = None;
                                v.edit(cx, |p| p.value(id, x));
                                cx.notify()
                            }),
                        ),
                );
            }
            menu = menu.child(r)
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .child(menu)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    cx.stop_propagation();
                    v.popup = None;
                    cx.notify()
                }),
            )
    }
    fn keys(&self, cx: &Context<Self>, p: &Player, w: &Window) -> Div {
        let width = f32::from(w.viewport_size().width) - 12.;
        let height = f32::from(w.viewport_size().height) - 83.;
        let mut layer = div()
            .relative()
            .flex_none()
            .ml(px(6.))
            .w(px(width))
            .h(px(height))
            .bg(rgb(0x171717))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    v.focus.focus(w, cx);
                    v.edit(cx, |p| {
                        if !p.paused {
                            p.drag = Drag::Note;
                            p.pointer(w, e.position)
                        }
                    })
                }),
            );
        for key in geometry(p.settings, width, height) {
            let down = p.held.iter().any(|h| h.key == key.note);
            let ink = if key.dark { 0xffe651 } else { 0x183fbd };
            let bg = match (key.dark, down) {
                (true, true) => 0x9b5654,
                (false, true) => 0xc98885,
                (true, false) => 0x080808,
                _ => 0xf8f8f6,
            };
            let mut cell = div()
                .absolute()
                .top_0()
                .left(px(key.x))
                .w(px((key.w - 0.65).max(1.)))
                .h(px(key.h))
                .bg(rgb(bg))
                .overflow_hidden();
            if let Some(i) = key
                .note
                .checked_sub(p.settings.first())
                .filter(|i| *i < KEYS.len() as u8)
            {
                cell = cell.child(
                    label(KEYS[i as usize].to_uppercase(), ink)
                        .text_center()
                        .w_full()
                        .text_size(px(8.))
                        .absolute()
                        .bottom(px(if key.dark { 2. } else { key.h * 0.33 - 11. })),
                );
            }
            if key.note.is_multiple_of(12) && key.w >= 9.5 {
                cell = cell.child(
                    label(format!("C{}", key.note as i16 / 12 - 1), 0x212121)
                        .absolute()
                        .bottom_0()
                        .text_center()
                        .w_full()
                        .whitespace_nowrap()
                        .line_height(px(9.))
                        .text_size(px((key.w * 0.63).clamp(6., 10.))),
                );
            }
            layer = layer.child(cell)
        }
        layer
    }
    fn end(&self, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade()
            && owner.read(cx).keys.drag != Drag::None
        {
            self.edit(cx, Player::release_mouse)
        }
    }
}
impl Render for Piano {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .bg(rgb(0x3e3e3e))
            .text_size(px(11.))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.is_held {
                    return;
                }
                let name = k.keystroke.key.as_str();
                if name == "escape" && v.popup.take().is_some() {
                    cx.notify();
                    return;
                }
                if name == "escape" || (k.keystroke.modifiers.alt && matches!(name, "k" | "л")) {
                    v.edit(cx, |p| p.release_all(false));
                    w.remove_window();
                    return;
                }
                if name == "space" && !k.keystroke.modifiers.alt {
                    let _ = v.owner.update(cx, |l, cx| {
                        if k.keystroke.modifiers.control {
                            if l.state.as_ref().is_some_and(|s| s.midi_take.is_some()) {
                                l.send(Action::AbortCapture)
                            }
                        } else if k.keystroke.modifiers.shift {
                            if l.record_targets.iter().any(|id| {
                                l.state.as_ref().is_some_and(|s| {
                                    s.music.console.iter().any(|r| r.id == *id && r.midi_track)
                                })
                            }) {
                                l.record();
                            } else {
                                l.status = crate::tr(
                                    "Выберите инструмент и нажмите ○ MIDI для подготовки к записи",
                                )
                                .into();
                            }
                        } else {
                            l.toggle();
                        }
                        cx.notify()
                    });
                    return;
                }
                if k.keystroke.modifiers.control || k.keystroke.modifiers.alt {
                    return;
                }
                v.edit(cx, |p| {
                    if !p.paused {
                        p.error = false;
                        p.key(name, true)
                    }
                })
            }))
            .on_key_up(cx.listener(|v, k: &KeyUpEvent, _, cx| {
                v.edit(cx, |p| p.key(&k.keystroke.key, false))
            }))
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, w, cx| {
                if let Some(owner) = v.owner.upgrade()
                    && owner.read(cx).keys.drag != Drag::None
                {
                    if e.dragging() {
                        v.edit(cx, |p| p.pointer(w, e.position))
                    } else {
                        v.end(cx)
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| v.end(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|v, _, _, cx| v.end(cx)));
        if let Some(owner) = self.owner.upgrade() {
            let v = owner.read(cx);
            let p = &v.keys;
            if let Some(s) = v.state.as_ref() {
                let ui = Chrome::from_live(v);
                body = body
                    .bg(rgb(ui.panel))
                    .text_color(rgb(ui.text))
                    .child(self.routes(cx, v, s))
                    .child(self.controls(ui, cx, p))
                    .child(self.keys(cx, p, w))
                    .child(
                        label("◢", MUTED)
                            .absolute()
                            .right_0()
                            .bottom_0()
                            .text_size(px(9.))
                            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                cx.stop_propagation();
                                w.start_window_resize(ResizeEdge::BottomRight)
                            }),
                    );
                if let Some(id) = self.popup {
                    body = body.child(self.menu(ui, cx, p, id))
                }
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{MOUSE, Player, Settings, geometry, touch};
    #[test]
    fn native_range_and_key_overlap() {
        let s = Settings::default();
        assert_eq!(s.range(), (21, 108));
        let keys = geometry(s, 520., 60.);
        assert_eq!(keys.len(), 88);
        assert_eq!(keys.iter().filter(|k| !k.dark).count(), 52);
        for k in keys {
            let at = touch(s, 520., 60., k.x + k.w * 0.5, k.h * 0.92).unwrap();
            assert_eq!(at.0, k.note);
            assert!((116..=117).contains(&at.1))
        }
        for octave in -1..=7 {
            for span in 2..=11 {
                let p = Settings { octave, span, ..s };
                let (lo, hi) = p.range();
                assert!(lo <= p.first() && hi >= p.first() + 17 && hi <= 127)
            }
        }
    }
    #[test]
    fn chord_release_across_pitch_and_channel_changes() {
        let mut p = Player::default();
        for k in ["a", "e", "g", "a"] {
            p.key(k, true)
        }
        assert_eq!(p.queue, [[144, 60, 100], [144, 63, 100], [144, 67, 100]]);
        p.press(MOUSE, 60, 90);
        p.settings.transpose = 2;
        p.key("ф", false);
        assert_eq!(p.queue.len(), 3);
        p.release(MOUSE);
        assert_eq!(p.queue.pop(), Some([128, 60, 0]));
        p.configure(Settings {
            channel: 4,
            ..p.settings
        });
        assert!(p.held.is_empty());
        assert_eq!(p.queue.len(), 5);
        p.key("a", true);
        p.release_all(true);
        assert_eq!(
            p.queue[5..],
            [
                [147, 62, 100],
                [131, 62, 0],
                [179, 64, 0],
                [179, 123, 0],
                [179, 121, 0]
            ]
        );
    }
}
