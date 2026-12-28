// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-05 / MIDI-05. Each row reads native events on one MIDI channel.
//! The editor owns only a draft. The engine is authoritative for history.
use super::*;
use std::cell::Cell;
use std::rc::Rc;
mod names;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Lane {
    #[default]
    Velocity,
    Cc(i64),
    Pitch,
    Pressure,
    Poly(i64),
    Program,
}

#[derive(Default)]
pub(super) struct Lanes {
    names: names::Picker,
    primary: Lane,
    pub(super) extra: Option<Lane>,
    pub(super) editor: Option<Editor>,
}

impl Lanes {
    pub(super) fn rows(&self) -> impl Iterator<Item = (usize, Lane)> {
        std::iter::once(self.primary).chain(self.extra).enumerate()
    }
    fn set(&mut self, index: usize, lane: Lane) {
        if index == 0 {
            self.primary = lane;
        } else {
            self.extra = Some(lane);
        }
    }
    fn get(&self, index: usize) -> Lane {
        if index == 0 {
            self.primary
        } else {
            self.extra.unwrap_or(Lane::Cc(1))
        }
    }
    pub(super) fn info(&self) -> Vec<Value> {
        self.rows()
            .map(|(_, kind)| json!({"kind":kind.tag(),"number":kind.number()}))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Event {
    tick: i64,
    value: i64,
    msb: i64,
    lsb: i64,
}

// Hit testing precedes snapping. In particular a click past a partial last
// cell must never land on the previous controller, even on a zoomed page.
fn lane_target(
    points: &[Event],
    page: std::ops::Range<i64>,
    x: f32,
    scale: f32,
    snap: i64,
    erase: bool,
) -> Option<(i64, Option<Event>)> {
    if page.is_empty() || !(0.0..(page.end - page.start) as f32 * scale).contains(&x) {
        return None;
    }
    let hit = points
        .iter()
        .filter_map(|p| {
            let distance = ((p.tick - page.start) as f32 * scale + 3. - x).abs();
            (distance <= 5.).then_some((distance, p))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, point)) = hit {
        return Some((point.tick, Some(*point)));
    }
    // Right-click erases a hit, not the event at the start of an empty cell.
    if erase {
        return None;
    }
    let offset = ((x / scale).floor() as i64).min(page.end - page.start - 1);
    Some((page.start + offset / snap * snap, None))
}

/// Clip a native controller curve at the visible grid edges. A step
/// retains the previous value until the next event, even across a page.
fn contour(points: &[Event], discrete: bool, range: std::ops::Range<i64>) -> Vec<(i64, f32)> {
    let mut path = Vec::new();
    if range.is_empty() {
        return path;
    }
    let first = points
        .partition_point(|p| p.tick < range.start)
        .saturating_sub(1);
    let Some(mut a) = points.get(first) else {
        return path;
    };
    if a.tick >= range.end {
        return path;
    }
    for b in &points[first + 1..] {
        let start = a.tick.max(range.start);
        let end = b.tick.min(range.end);
        let value = |tick: i64| {
            if discrete || b.tick == a.tick {
                a.value as f32
            } else {
                a.value as f32
                    + (b.value - a.value) as f32 * (tick - a.tick) as f32 / (b.tick - a.tick) as f32
            }
        };
        if path.is_empty() {
            path.push((start, value(start)));
        }
        path.push((end, value(end)));
        if b.tick >= range.end {
            return path;
        }
        if discrete || b.tick == a.tick {
            path.push((b.tick, b.value as f32));
        }
        a = b;
    }
    if path.is_empty() {
        path.push((a.tick.max(range.start), a.value as f32));
    }
    path.push((range.end, a.value as f32));
    path
}

impl Lane {
    fn discrete(self, clip: &Clip, channel: i64) -> Option<bool> {
        let (_, _, _, style) = clip.interpolation.iter().find(|(kind, n, ch, _)| {
            *ch == channel && self.tag() == kind && self.number().unwrap_or(-1) == *n
        })?;
        match style.as_str() {
            "linear" => Some(false),
            "discrete" => Some(true),
            _ => None,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Velocity => "velocity",
            Self::Cc(_) => "cc",
            Self::Pitch => "pitch",
            Self::Pressure => "pressure",
            Self::Poly(_) => "poly",
            Self::Program => "program",
        }
    }
    fn number(self) -> Option<i64> {
        match self {
            Self::Cc(n) | Self::Poly(n) => Some(n),
            _ => None,
        }
    }
    fn max(self) -> i64 {
        if self == Self::Pitch { 16383 } else { 127 }
    }
    fn caption(self) -> String {
        match self {
            Self::Velocity => "Velocity".into(),
            Self::Cc(n) => format!("CC {n}"),
            Self::Pitch => crate::tr("Бендер").into(),
            Self::Pressure => crate::tr("Давление").into(),
            Self::Poly(n) => crate::i18n::message("Поли {}", &[format_args!("{}", name(n))]),
            Self::Program => crate::tr("Программа").into(),
        }
    }
    fn events(self, clip: &Clip, channel: i64, range: std::ops::Range<i64>) -> Vec<Event> {
        let mut points = Vec::new();
        let mut add = |tick, value, msb, lsb| {
            if range.contains(&tick) {
                points.push(Event {
                    tick,
                    value,
                    msb,
                    lsb,
                });
            }
        };
        match self {
            Self::Velocity => (),
            Self::Cc(n) => {
                for &[tick, cc, value, ch] in &clip.cc {
                    if cc == n && ch == channel {
                        add(tick, value, 0, 0);
                    }
                }
            }
            Self::Program => {
                for &[tick, msb, lsb, value, ch] in &clip.programs {
                    if ch == channel {
                        add(tick, value, msb, lsb);
                    }
                }
            }
            _ => {
                for (tick, kind, value, ch, key) in &clip.expression {
                    if channel == *ch && kind == self.tag() && self.number().unwrap_or(-1) == *key {
                        add(*tick, *value, 0, 0);
                    }
                }
            }
        }
        points
    }
    fn action(self, clip: &str, channel: i64, point: Event) -> Option<Action> {
        let Event {
            tick,
            value,
            msb,
            lsb,
        } = point;
        let edit = match self {
            Self::Velocity => return None,
            Self::Cc(0 | 32) => return None,
            Self::Cc(cc) => {
                json!({"op":"music.cc","clip":clip,"tick":tick,"controller":cc,"channel":channel,"value":value})
            }
            Self::Program => {
                json!({"op":"music.program","clip":clip,"tick":tick,"bank_msb":msb,"bank_lsb":lsb,"channel":channel,"program":value})
            }
            _ => {
                json!({"op":"music.expression","clip":clip,"tick":tick,"kind":self.tag(),"channel":channel,
                      "key":self.number().unwrap_or(-1),"value":value})
            }
        };
        Some(Action::Music(edit))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Channel,
    Tick,
    Number,
    Value,
    Msb,
    Lsb,
}

#[derive(Clone)]
pub(super) struct Editor {
    clip: String,
    rev: u64,
    index: usize,
    kind: Lane,
    channel: i64,
    point: Event,
    field: Field,
    replace: bool,
}

impl Editor {
    fn fields(&self) -> Vec<(Field, &'static str)> {
        use Field::*;
        let mut rows = vec![
            (Channel, crate::tr("Канал")),
            (Tick, crate::tr("Тик в клипе")),
        ];
        match self.kind {
            Lane::Cc(_) => rows.push((Number, crate::tr("Контроллер"))),
            Lane::Poly(_) => rows.push((Number, crate::tr("Клавиша MIDI"))),
            Lane::Program => {
                rows.extend([(Msb, crate::tr("Банк MSB")), (Lsb, crate::tr("Банк LSB"))])
            }
            _ => (),
        }
        if self.kind != Lane::Velocity {
            rows.push((
                Value,
                if self.kind == Lane::Program {
                    crate::tr("Программа")
                } else {
                    crate::tr("Значение")
                },
            ));
        }
        rows
    }
    fn read(&self, field: Field) -> i64 {
        match field {
            Field::Channel => self.channel + 1,
            Field::Tick => self.point.tick,
            Field::Number => self.kind.number().unwrap_or(0),
            Field::Value => self.point.value,
            Field::Msb => self.point.msb,
            Field::Lsb => self.point.lsb,
        }
    }
    fn set(&mut self, value: i64, clip: &Clip) {
        let hi = match self.field {
            Field::Channel => 16,
            Field::Tick => (clip.length - 1).clamp(0, 1_000_000_000),
            Field::Number if matches!(self.kind, Lane::Cc(_)) => 119,
            Field::Value => self.kind.max(),
            _ => 127,
        };
        let v = value.clamp(i64::from(self.field == Field::Channel), hi);
        match self.field {
            Field::Channel => self.channel = v - 1,
            Field::Tick => self.point.tick = v,
            Field::Number => {
                self.kind = if matches!(self.kind, Lane::Cc(_)) {
                    Lane::Cc(v)
                } else {
                    Lane::Poly(v)
                }
            }
            Field::Value => self.point.value = v,
            Field::Msb => self.point.msb = v,
            Field::Lsb => self.point.lsb = v,
        }
        if matches!(self.field, Field::Channel | Field::Tick | Field::Number) {
            self.reload(clip);
        }
    }
    fn reload(&mut self, clip: &Clip) {
        let t = self.point.tick;
        if let Some(point) = self.kind.events(clip, self.channel, t..t + 1).first() {
            self.point = *point;
        }
    }
}

fn channel(roll: &Roll, c: &Clip) -> i64 {
    if drums(c) { 9 } else { roll.channel }
}

impl Live {
    fn open_event_editor(&mut self, index: usize, tick: i64, point: Option<Event>) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let kind = self.roll.lanes.get(index);
        let mut draft = Editor {
            clip: c.id.clone(),
            rev: s.snap.version.revision,
            index,
            kind,
            channel: channel(&self.roll, c),
            point: point.unwrap_or(Event {
                tick,
                value: if kind == Lane::Pitch { 8192 } else { 0 },
                msb: 0,
                lsb: 0,
            }),
            field: if kind == Lane::Velocity {
                Field::Tick
            } else {
                Field::Value
            },
            replace: true,
        };
        draft.reload(c);
        self.roll.lanes.names.close();
        self.roll.lanes.editor = Some(draft);
    }
    fn apply_event_editor(&mut self, write: bool, delete: bool) {
        if self.waiting {
            return;
        }
        let Some(draft) = self.roll.lanes.editor.as_ref() else {
            return;
        };
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        if c.id != draft.clip || draft.rev != s.snap.version.revision {
            self.roll.lanes.editor = None;
            self.status = crate::tr("Клип изменился. Выберите событие заново").into();
            return;
        }
        if matches!(draft.kind, Lane::Cc(0 | 32)) {
            self.status = crate::tr("Выберите «Программа» и укажите банк MSB и LSB").into();
            return;
        }
        let mut point = draft.point;
        if delete {
            point.value = -1;
        }
        let channel = if drums(c) { 9 } else { draft.channel };
        let action = draft.kind.action(&draft.clip, channel, point);
        let (index, kind) = (draft.index, draft.kind);
        if self.roll.channel != channel {
            self.roll.set_notes(&[]);
        }
        self.roll.channel = channel;
        self.roll.page = point.tick / (self.roll.step * 16);
        self.roll.lanes.set(index, kind);
        self.roll.lanes.editor = None;
        if write && let Some(action) = action {
            self.send(action);
        }
    }
    pub(super) fn event_editor_key(&mut self, k: &Keystroke) -> bool {
        let Some(editor) = self.roll.lanes.editor.as_mut() else {
            return false;
        };
        let Some(c) = self
            .state
            .as_deref()
            .and_then(|s| s.music.clips.iter().find(|c| c.id == editor.clip))
        else {
            self.roll.lanes.editor = None;
            return false;
        };
        if k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            self.roll.lanes.editor = None;
            return false;
        }
        if self.roll.lanes.names.open() {
            self.midnam_key(k);
            return true;
        }
        match k.key.as_str() {
            "escape" => self.roll.lanes.editor = None,
            "enter" | "return" => self.apply_event_editor(true, false),
            "tab" => {
                let fields = editor.fields();
                let i = fields
                    .iter()
                    .position(|(f, _)| *f == editor.field)
                    .unwrap_or_default();
                editor.field = fields[(i + if k.modifiers.shift {
                    fields.len() - 1
                } else {
                    1
                }) % fields.len()]
                .0;
                if drums(c) && editor.field == Field::Channel {
                    editor.field = if k.modifiers.shift {
                        fields.last().unwrap().0
                    } else {
                        Field::Tick
                    };
                }
                editor.replace = true;
            }
            "up" | "down" => {
                let delta = if k.key == "up" { 1 } else { -1 };
                editor.set(editor.read(editor.field) + delta, c);
                editor.replace = true;
            }
            "backspace" => {
                editor.set(editor.read(editor.field) / 10, c);
                editor.replace = false;
            }
            n if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() => {
                let prev = if editor.replace {
                    0
                } else {
                    editor.read(editor.field)
                };
                editor.set(prev * 10 + i64::from(n.as_bytes()[0] - b'0'), c);
                editor.replace = false;
            }
            _ => return false,
        }
        true
    }
    pub(super) fn lane_header(&self, cx: &Context<Self>, c: &Clip, index: usize, base: i64) -> Div {
        let kind = self.roll.lanes.get(index);
        let extra = self.roll.lanes.extra.is_some();
        let tick = self.roll.visible(c).map_or(base, |n| n[0]);
        let channel = channel(&self.roll, c);
        let mode = kind.discrete(c, channel);
        let id = c.id.clone();
        let height = |normal| px(if mode.is_some() { 15. } else { normal });
        stack()
            .w(px(KEY))
            .h(px(64.))
            .flex_none()
            .px(px(2.))
            .justify_center()
            .gap(px(1.))
            .child(
                tool(
                    cx,
                    ("events", index),
                    crate::tr("События ▴"),
                    false,
                    move |v, _, _| v.open_event_editor(index, tick, None),
                )
                .text_size(px(11.))
                .h(height(18.))
                .px_0(),
            )
            .child(
                tool(
                    cx,
                    ("lane", index),
                    kind.caption(),
                    kind != Lane::Velocity,
                    move |v, _, _| {
                        let next = match kind {
                            Lane::Velocity => Lane::Cc(1),
                            Lane::Cc(1) => Lane::Cc(7),
                            Lane::Cc(7) => Lane::Cc(10),
                            Lane::Cc(10) => Lane::Cc(11),
                            Lane::Cc(11) => Lane::Cc(64),
                            _ => Lane::Velocity,
                        };
                        v.roll.lanes.set(index, next);
                    },
                )
                .px_0()
                .h(height(23.))
                .text_size(px(11.)),
            )
            .when_some(mode,|b,discrete|{
                b.child(tool(cx,("lane-style",index),if discrete {crate::tr("Ступени")}else{crate::tr("Линия")},false,
                    move |v,_,_|{
                        let (before,after)=if discrete{("discrete","linear")}else{("linear","discrete")};
                        v.send(Action::Music(json!({"op":"music.interpolation","clip":id,
                            "channel":channel,"kind":kind.tag(),"number":kind.number().unwrap_or(-1),
                            "before":before,"after":after})));
                    }).px_0().h(height(15.)).text_size(px(11.)))
            })
            .child(
                tool(
                    cx,
                    ("lane-two", index),
                    if extra {
                        crate::tr("− Полоса")
                    } else {
                        crate::tr("+ Полоса")
                    },
                    false,
                    move |v, _, _| {
                        v.roll.lanes.editor = None;
                        if let Some(other) = v.roll.lanes.extra.take() {
                            if index == 0 {
                                v.roll.lanes.primary = other;
                            }
                        } else {
                            v.roll.lanes.extra = Some(if kind == Lane::Cc(1) {
                                Lane::Cc(11)
                            } else {
                                Lane::Cc(1)
                            });
                        }
                    },
                )
                .px_0()
                .h(height(18.))
                .text_size(px(11.)),
            )
    }

    pub(super) fn event_lane(
        &self,
        cx: &Context<Self>,
        c: &Clip,
        grid: GridPos,
        index: usize,
        mut lane: Div,
    ) -> Div {
        let kind = self.roll.lanes.get(index);
        let channel = channel(&self.roll, c);
        let step = self.roll.step;
        let base = grid.base;
        let length = c.length;
        let scale = grid.scale;
        let range = base..(base + 16 * step).min(length);
        let mut events = kind.events(c, channel, 0..length);
        let curve = kind
            .discrete(c, channel)
            .map(|d| contour(&events, d, range.clone()))
            .unwrap_or_default();
        events.retain(|e| range.contains(&e.tick));
        let points = Rc::new(events);
        let geometry = Rc::new(Cell::new(Bounds::default()));
        let target = geometry.clone();
        let paint = points.clone();
        let color = match kind {
            Lane::Pitch => 0x87c9e8,
            Lane::Program => 0xaedd99,
            Lane::Pressure | Lane::Poly(_) => 0xe6a8cb,
            _ => GOLD,
        };
        lane = lane.cursor_crosshair().child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    target.set(b);
                    let bend = kind == Lane::Pitch;
                    let from = if bend { b.center().y } else { b.bottom() };
                    if bend {
                        window.paint_quad(fill(
                            Bounds::new(point(b.left(), from), size(b.size.width, px(1.))),
                            rgb(0x73808a),
                        ));
                    }
                    if let Some((first, rest)) = curve.split_first() {
                        let at = |&(tick, value): &(i64, f32)| {
                            point(
                                b.left() + px((tick - base) as f32 * scale),
                                b.bottom()
                                    - px(1.)
                                    - (b.size.height - px(2.)) * (value / kind.max() as f32),
                            )
                        };
                        let mut path = PathBuilder::stroke(px(1.25));
                        path.move_to(at(first));
                        for next in rest {
                            path.line_to(at(next));
                        }
                        if let Ok(p) = path.build() {
                            window.paint_path(p, rgb(color));
                        }
                    }
                    for event in paint.iter() {
                        let x = b.left() + px((event.tick - base) as f32 * scale);
                        let y =
                            b.bottom() - b.size.height * (event.value as f32 / kind.max() as f32);
                        let high = from.min(y).min(b.bottom() - px(2.));
                        let low = from.max(y).max(high + px(2.));
                        window.paint_quad(fill(
                            Bounds::new(point(x, high), size(px(6.), low - high)),
                            rgb(color),
                        ));
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        let mut next = 0.;
        for event in points.iter() {
            let at = (event.tick - base) as f32 * scale;
            if at < next {
                continue;
            }
            let text = if kind == Lane::Program {
                format!("{} · {} / {}", event.value, event.msb, event.lsb)
            } else {
                event.value.to_string()
            };
            next = at + 15. + text.len() as f32 * 6.;
            lane = lane.child(
                label(text, INK)
                    .absolute()
                    .top_0()
                    .left(px(at + 8.))
                    .text_size(px(11.)),
            );
        }
        for button in [MouseButton::Left, MouseButton::Right] {
            let geometry = geometry.clone();
            let id = c.id.clone();
            let points = points.clone();
            lane = lane.on_mouse_down(
                button,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if v.waiting {
                        return;
                    }
                    let b = geometry.get();
                    if b.size.height <= px(0.) {
                        return;
                    }
                    let x = f32::from(e.position.x - b.left());
                    let Some((tick, nearest)) = lane_target(
                        &points,
                        base..(base + 16 * step).min(length),
                        x,
                        scale,
                        if e.modifiers.alt { 1 } else { step },
                        button == MouseButton::Right,
                    ) else {
                        return;
                    };
                    let y = f32::from(b.bottom() - e.position.y) / f32::from(b.size.height);
                    let value = (y.clamp(0., 1.) * kind.max() as f32).round() as i64;
                    let mut event = nearest.unwrap_or(Event {
                        tick,
                        value,
                        msb: 0,
                        lsb: 0,
                    });
                    if button == MouseButton::Left && (kind == Lane::Program || e.modifiers.shift) {
                        v.open_event_editor(index, tick, Some(event));
                    } else {
                        event.value = if button == MouseButton::Right {
                            -1
                        } else {
                            value
                        };
                        if let Some(action) = kind.action(&id, channel, event) {
                            v.send(action);
                        }
                    }
                    cx.notify();
                }),
            );
        }
        lane
    }

    pub(super) fn event_editor(&self, cx: &Context<Self>, c: &Clip) -> Option<Div> {
        let d = self.roll.lanes.editor.as_ref().filter(|d| d.clip == c.id)?;
        if self.roll.lanes.names.open() {
            return Some(self.midnam_panel(cx, d));
        }
        let key = self.roll.visible(c).map_or(60, |n| n[1]);
        let mut panel = stack()
            .absolute()
            .bottom(px(96.))
            .left(px(4.))
            .w(px(358.))
            .bg(dialog_style::raised(0x303031))
            .p_2()
            .gap(px(4.))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.roll.lanes.editor = None;
                cx.notify();
            }))
            .child(
                pack()
                    .child(
                        label(
                            crate::i18n::message(
                                "MIDI   ·   Полоса {}",
                                &[format_args!("{}", d.index + 1)],
                            ),
                            GOLD,
                        )
                        .flex_1(),
                    )
                    .child(tool(cx, "event-device", "MIDNAM…", false, |v, _, _| {
                        v.open_midnam()
                    }))
                    .child(tool(cx, "event-close", "×", false, |v, _, _| {
                        v.roll.lanes.editor = None
                    })),
            );
        let choices = [
            (Lane::Velocity, "Velocity"),
            (Lane::Cc(1), crate::tr("Контроллер")),
            (Lane::Pitch, crate::tr("Бендер")),
            (Lane::Pressure, crate::tr("Давление")),
            (Lane::Poly(key), crate::tr("По нотам")),
            (Lane::Program, crate::tr("Программа")),
        ];
        for (row, chunk) in choices.chunks(3).enumerate() {
            let mut line = pack();
            for (col, &(kind, text)) in chunk.iter().enumerate() {
                line = line.child(
                    tool(
                        cx,
                        ("event-type", row * 3 + col),
                        text,
                        d.kind.tag() == kind.tag(),
                        move |v, _, _| {
                            let Some(editor) = v.roll.lanes.editor.as_mut() else {
                                return;
                            };
                            if editor.kind.tag() != kind.tag() {
                                editor.kind = kind;
                                editor.point.value = if kind == Lane::Pitch { 8192 } else { 0 };
                                editor.point.msb = 0;
                                editor.point.lsb = 0;
                                if let Some(clip) = v.state.as_deref().and_then(|s| {
                                    s.music.clips.iter().find(|c| c.id == editor.clip)
                                }) {
                                    editor.reload(clip);
                                }
                            }
                            editor.field = if editor.kind.number().is_some() {
                                Field::Number
                            } else if kind == Lane::Velocity {
                                Field::Tick
                            } else {
                                Field::Value
                            };
                            editor.replace = true;
                        },
                    )
                    .flex_1(),
                );
            }
            panel = panel.child(line);
        }
        for (i, (field, title)) in d.fields().into_iter().enumerate() {
            let locked = field == Field::Channel && drums(c);
            let mut line = pack()
                .h(px(24.))
                .child(label(title, INK).w(px(124.)).text_size(px(12.)));
            for (j, delta) in [-1, 0, 1].into_iter().enumerate() {
                let text = match delta {
                    -1 => "−".into(),
                    1 => "+".into(),
                    _ => d.read(field).to_string(),
                };
                let control = tool(
                    cx,
                    ("event-field", 3 * i + j),
                    text,
                    delta == 0 && field == d.field,
                    move |v, _, _| {
                        if locked {
                            return;
                        }
                        let Some(editor) = v.roll.lanes.editor.as_mut() else {
                            return;
                        };
                        editor.field = field;
                        editor.replace = true;
                        if delta != 0
                            && let Some(clip) = v
                                .state
                                .as_deref()
                                .and_then(|s| s.music.clips.iter().find(|c| c.id == editor.clip))
                        {
                            editor.set(editor.read(field) + delta, clip);
                        }
                    },
                )
                .w(px(if delta == 0 { 138. } else { 34. }));
                line = line.child(if locked {
                    control.opacity(0.55)
                } else {
                    control
                });
            }
            panel = panel.child(line);
        }
        let hint = match d.kind {
            Lane::Pitch => crate::tr("0…16383   ·   Центр 8192"),
            Lane::Cc(0 | 32) => crate::tr("Для выбора банка откройте «Программа»"),
            Lane::Program => crate::tr("Банк и программа 0…127   ·   Одна отмена"),
            Lane::Velocity => crate::tr("Меняйте силу нажатия за столбики нот"),
            Lane::Poly(_) => crate::tr("Давление 0…127 для одной клавиши"),
            _ => crate::tr("Цифры и стрелки   ·   Tab для перехода"),
        };
        let mut actions = pack().child(
            tool(
                cx,
                "event-show",
                crate::tr("Показать"),
                false,
                |v, _, _| v.apply_event_editor(false, false),
            )
            .flex_1(),
        );
        if !matches!(d.kind, Lane::Velocity | Lane::Cc(0 | 32)) {
            actions = actions
                .child(
                    tool(
                        cx,
                        "event-delete",
                        crate::tr("Удалить"),
                        false,
                        |v, _, _| v.apply_event_editor(true, true),
                    )
                    .flex_1(),
                )
                .child(
                    tool(
                        cx,
                        "event-write",
                        crate::tr("Записать"),
                        true,
                        |v, _, _| v.apply_event_editor(true, false),
                    )
                    .flex_1(),
                );
        }
        Some(
            panel
                .child(
                    label(
                        self.roll
                            .lanes
                            .names
                            .hint(c, d)
                            .unwrap_or_else(|| hint.to_string()),
                        MUTED,
                    )
                    .text_size(px(11.))
                    .h(px(19.))
                    .truncate(),
                )
                .child(actions),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, contour, lane_target};

    #[test]
    fn controller_hit_precedes_snap_and_clip_end_is_exclusive() {
        let event = Event {
            tick: 7680,
            value: 67,
            msb: 7,
            lsb: 11,
        };
        let points = [
            event,
            Event {
                tick: 7900,
                value: 77,
                ..event
            },
        ];
        let at = |x, snap, erase| lane_target(&points, 7680..7920, x, 0.25, snap, erase);
        assert_eq!(at(3., 480, true), Some((7680, Some(event))));
        assert_eq!(at(58., 480, true), Some((7900, Some(points[1]))));
        assert_eq!(at(39., 480, true), None); // empty space is never a delete
        assert_eq!(at(39., 480, false), Some((7680, None)));
        assert_eq!(at(39., 1, false), Some((7836, None)));
        for x in [-0.01, 60., 75., 119.] {
            assert_eq!(at(x, 480, false), None);
            assert_eq!(at(x, 480, true), None);
        }
    }

    #[test]
    fn native_interpolation_across_grid_edges() {
        let point = |tick, value| Event {
            tick,
            value,
            msb: 0,
            lsb: 0,
        };
        let row = [point(12, 20), point(24, 56), point(36, 8)];
        assert_eq!(
            contour(&row, false, 16..30),
            [(16, 32.), (24, 56.), (30, 32.)]
        );
        assert_eq!(
            contour(&row, true, 16..30),
            [(16, 20.), (24, 20.), (24, 56.), (30, 56.)]
        );
        assert_eq!(contour(&row, true, 40..50), [(40, 8.), (50, 8.)]);
        assert!(contour(&row, false, 0..12).is_empty());
    }
}
