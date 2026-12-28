// SPDX-License-Identifier: GPL-3.0-or-later
//! IO-01, IO-03. Audio and MIDI patchbays across strips. Reuse the same engine commands as
//! the local chooser. Cells own stable endpoint IDs, never mutable ordinals.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Bank {
    Tracks,
    Buses,
    Devices,
    Apps,
}
use Bank::{Apps, Buses, Devices, Tracks};
const BANKS: [(Bank, &str); 4] = [
    (Tracks, "Дорожки"),
    (Buses, "Шины"),
    (Devices, "Устройства"),
    (Apps, "Приложения"),
];
impl Bank {
    fn internal(self) -> bool {
        matches!(self, Tracks | Buses)
    }
}
// An armed replacement keeps stable route IDs, not row/column ordinals.
// It never leaves this local dialog as an editable workspace preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
struct Origin {
    route: u64,
    out: u32,
    target: u64,
    input: u32,
    count: u32,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Grid {
    #[serde(default)]
    midi: bool,
    sources: Bank,
    targets: Bank,
    row: usize,
    column: usize,
    #[serde(skip)]
    group: usize,
    #[serde(skip)]
    origin: Option<Origin>,
    #[serde(skip)]
    selection_lost: bool,
}
impl Default for Grid {
    fn default() -> Self {
        Self {
            midi: false,
            sources: Tracks,
            targets: Buses,
            row: 0,
            column: 0,
            group: 0,
            origin: None,
            selection_lost: false,
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum End<'a> {
    Strip(&'a Strip, u32),
    External(&'a str),
}
impl End<'_> {
    fn caption(self) -> String {
        match self {
            Self::External(name) => keyboard::caption(name),
            Self::Strip(r, n) => format!("{}  ·  {}", r.name, n + 1),
        }
    }
    fn color(self, s: &State) -> u32 {
        match self {
            Self::External(_) => 0x617786,
            Self::Strip(r, _) => Live::route_tint(s, r),
        }
    }
}

pub(super) fn external_ports(s: &State, source: bool, midi: bool, apps: bool) -> &[String] {
    match (midi, source, apps) {
        (true, true, false) => &s.ports.midi_inputs,
        (true, false, false) => &s.ports.midi_outputs,
        (true, true, true) => &s.ports.midi_sources,
        (true, false, true) => &s.ports.midi_sinks,
        (false, true, false) => &s.ports.inputs,
        (false, false, false) => &s.ports.outputs,
        (false, true, true) => &s.ports.app_sources,
        (false, false, true) => &s.ports.app_sinks,
    }
}

fn via_effect<'a>(
    a: End<'a>,
    b: End<'a>,
    midi: bool,
) -> Option<&'a daw_control::engine::PortEffect> {
    let (r, n, p, input) = match (a, b) {
        (End::Strip(r, n), End::External(p)) => (r, n, p, false),
        (End::External(p), End::Strip(r, n)) => (r, n, p, true),
        _ => return None,
    };
    if midi || r.master || r.io_processors.is_empty() {
        return None;
    }
    let direct = if input {
        &r.external_in
    } else {
        &r.external_out
    };
    if direct.iter().any(|(ch, name)| *ch == n && name == p) {
        return None;
    }
    r.io_processors
        .iter()
        .find(|x| x.input == input && x.channel == n)
}

pub(super) fn remembered(a: End, b: End, midi: bool) -> bool {
    match (a, b) {
        (End::Strip(r, n), End::External(p)) | (End::External(p), End::Strip(r, n))
            if !r.master =>
        {
            let input = matches!(a, End::External(_));
            (!midi
                && r.io_processors
                    .iter()
                    .any(|fx| fx.input == input && fx.channel == n && fx.hint == p))
                || r.port_hints
                    .iter()
                    .any(|h| h.input == input && h.midi == midi && h.channel == n && h.name == p)
        }
        _ => false,
    }
}

fn endpoints(s: &State, bank: Bank, source: bool, midi: bool) -> Vec<End<'_>> {
    if bank.internal() {
        s.music
            .console
            .iter()
            .filter(|r| (r.bus || r.master) == (bank == Buses) && !(source && r.master))
            .flat_map(|r| {
                let n = match (midi, source) {
                    (true, true) => r.midi_outputs,
                    (true, false) => r.midi_inputs,
                    (false, true) => r.outputs,
                    (false, false) => r.inputs,
                };
                (0..n).map(move |n| End::Strip(r, n))
            })
            .collect()
    } else {
        let ports = external_ports(s, source, midi, bank == Apps);
        ports.iter().map(|p| End::External(p)).collect()
    }
}

// None means that the graph owner does not admit this pair. In particular,
// master playback remains an explicit stereo pair and is not rewired here.
pub(super) fn connection(a: End, b: End, midi: bool) -> Option<(bool, Action)> {
    match (a, b) {
        (End::Strip(r, out), End::Strip(t, input)) if r.id != t.id && !r.master => {
            let on = (if midi { &r.midi_patch } else { &r.patch })
                .iter()
                .any(|(x, id, y)| *x == out && *y == input && id == &t.id);
            Some((
                on,
                Action::Console(
                    json!({"op":if midi {"console.midi_patch"} else {"console.patch"},"route":r.id,"out":out,"target":t.id,"in":input,"enabled":!on}),
                ),
            ))
        }
        (End::Strip(r, n), End::External(p)) | (End::External(p), End::Strip(r, n))
            if !r.master =>
        {
            let input = matches!(a, End::External(_));
            let ports = if midi {
                if input {
                    &r.midi_external_in
                } else {
                    &r.midi_external_out
                }
            } else if input {
                &r.external_in
            } else {
                &r.external_out
            };
            let on = ports.iter().any(|(ch, name)| *ch == n && name == p);
            // Keep an existing direct tap removable. All new JACK connections
            // on a processed channel use its external end.
            if let Some(fx) = via_effect(a, b, midi) {
                let on = fx.ports.iter().any(|name| name == p);
                return Some((
                    on,
                    Action::Console(json!({"op":"device.io_patch","route":r.id,
                    "input":input,"channel":n,"slot":fx.slot,"port":p,"enabled":!on})),
                ));
            }
            Some((
                on,
                Action::Console(
                    json!({"op":if midi {"device.midi_patch"} else {"device.patch"},"route":r.id,"channel":n,"input":input,"port":p,"enabled":!on}),
                ),
            ))
        }
        _ => None,
    }
}
type Links = [(u32, String, u32)];

fn complete(links: &Links, out: u32, target: &str, input: u32, n: u32) -> bool {
    (0..n).all(|offset| {
        links
            .iter()
            .any(|(x, id, y)| *x == out + offset && id == target && *y == input + offset)
    })
}

// When an output fans out, an Alt-click on an unconnected cell alone
// cannot tell which tap to move. Only infer a unique consecutive bank.
fn unique_group(links: &Links, out: u32, n: u32) -> Option<(&str, u32)> {
    let mut groups = links
        .iter()
        .filter(|(x, id, y)| *x == out && complete(links, out, id, *y, n));
    let (_, target, input) = groups.next()?;
    groups.next().is_none().then_some((target.as_str(), *input))
}

impl Live {
    pub(super) fn patch_selected(&mut self, cmd: Action, pair: bool, replace: bool) {
        let Action::Console(ref a) = cmd else {
            return self.send(cmd);
        };
        let midi = match a["op"].as_str() {
            Some("console.patch") => false,
            Some("console.midi_patch") => true,
            _ => return self.send(cmd),
        };
        let grid = self.connection_grid();
        let origin = grid.and_then(|g| g.origin);
        let count = if pair {
            2
        } else {
            grid.map_or(1, |g| 1u32 << g.group)
        };
        if !replace && origin.is_none() && count == 1 {
            return self.send(cmd);
        }
        let Some(s) = self.state.as_ref() else { return };
        let Some(r) = s.music.console.iter().find(|r| r.id == a["route"]) else {
            return;
        };
        let Some(t) = s.music.console.iter().find(|r| r.id == a["target"]) else {
            return;
        };
        let links = if midi { &r.midi_patch } else { &r.patch };
        let (Some(out), Some(input)) = (a["out"].as_u64(), a["in"].as_u64()) else {
            return;
        };
        let (out, input) = (out as u32, input as u32);
        let n = origin.map_or(count, |o| o.count);
        let present = complete(links, out, &t.id, input, n);
        let mut mode = if present { "remove" } else { "add" };
        let mut old_target = String::new();
        let mut old_in = 0;
        if replace || origin.is_some() {
            mode = "replace";
            if let Some(o) = origin {
                if r.id != o.route.to_string() || out != o.out || !replace {
                    self.status =
                        crate::tr("Для замены нажмите Alt и выберите новый вход в той же строке")
                            .into();
                    return;
                }
                old_target = o.target.to_string();
                old_in = o.input;
                if old_target == t.id && old_in == input {
                    self.connections(grid.map(|mut g| {
                        g.origin = None;
                        g
                    }));
                    self.status = crate::tr("Замена отменена").into();
                    return;
                }
            } else if present {
                if let (Some(mut g), Ok(route), Ok(target)) = (grid, r.id.parse(), t.id.parse()) {
                    g.origin = Some(Origin {
                        route,
                        out,
                        target,
                        input,
                        count: n,
                    });
                    self.connections(Some(g));
                    self.status =
                        crate::tr("Повторный Alt + щелчок по прежней связи отменяет выбор").into();
                } else {
                    self.status=crate::tr("Выберите свободное назначение или сначала укажите старую связь в общей матрице").into();
                }
                return;
            } else if let Some((id, i)) = unique_group(links, out, n) {
                old_target = id.to_owned();
                old_in = i;
            } else {
                self.status = crate::tr(
                    "Укажите прежнюю связь с Alt в общей матрице. Для добавления нажмите без Alt",
                )
                .into();
                return;
            }
        }
        let edit = json!({"op":"console.patch_bank","route":r.id,"out":out,"target":t.id,"in":input,
            "count":n,"type":if midi {"midi"}else{"audio"},"mode":mode,"old_target":old_target,"old_in":old_in});
        if let Some(mut g) = grid {
            g.origin = None;
            self.connections(Some(g));
        }
        self.send(Action::Console(edit))
    }
}
fn page(index: usize, count: usize, visible: usize) -> std::ops::Range<usize> {
    let visible = visible.max(1);
    let from = index.min(count.saturating_sub(1)) / visible * visible;
    from..(from + visible).min(count)
}
fn step(index: usize, count: usize, by: isize) -> usize {
    index.saturating_add_signed(by).min(count.saturating_sub(1))
}
// Rows are positions in a transient JACK list. Keep the same endpoint
// through a refresh, including when a new client sorts before it.
fn follow_port(old: &[End<'_>], next: &[End<'_>], index: usize) -> Option<usize> {
    let Some(wanted) = old.get(index) else {
        return next.is_empty().then_some(0);
    };
    next.iter().position(|candidate| match (wanted, candidate) {
        (End::External(a), End::External(b)) => a == b,
        (End::Strip(a, x), End::Strip(b, y)) => a.id == b.id && x == y,
        _ => false,
    })
}

fn only_match<T: Copy>(values: &[T], matches: impl Fn(T) -> bool) -> Option<usize> {
    let mut found = values
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, v)| matches(*v));
    let (index, _) = found.next()?;
    found.next().is_none().then_some(index)
}

impl Grid {
    pub(super) fn follow(&mut self, before: &State, after: &State) -> bool {
        if self.selection_lost {
            return false;
        }
        let old_rows = endpoints(before, self.sources, true, self.midi);
        let old_cols = endpoints(before, self.targets, false, self.midi);
        let rows = endpoints(after, self.sources, true, self.midi);
        let cols = endpoints(after, self.targets, false, self.midi);
        let mut row = follow_port(&old_rows, &rows, self.row);
        let mut column = follow_port(&old_cols, &cols, self.column);
        // A session opened with an empty JACK bank never had an active
        // cell to lose. Focus only an unambiguous remembered assignment
        // after refresh. The actual patch still requires an explicit click
        // or Enter. Never inherit a vacated cell by position.
        if old_rows.is_empty()
            && !rows.is_empty()
            && !self.sources.internal()
            && let Some(&target) = column.and_then(|c| cols.get(c))
        {
            row = only_match(&rows, |a| remembered(a, target, self.midi));
        }
        if old_cols.is_empty()
            && !cols.is_empty()
            && !self.targets.internal()
            && let Some(&source) = row.and_then(|r| rows.get(r))
        {
            column = only_match(&cols, |b| remembered(source, b, self.midi));
        }
        if row == Some(self.row) && column == Some(self.column) {
            return false;
        }
        self.selection_lost = row.is_none() || column.is_none();
        if self.selection_lost {
            self.origin = None;
        }
        self.row = row.unwrap_or(0);
        self.column = column.unwrap_or(0);
        true
    }

    pub(super) fn initial(midi: bool) -> Self {
        Self {
            midi,
            targets: if midi { Tracks } else { Buses },
            ..Self::default()
        }
    }
    fn bundle_target(
        self,
        rows: &[End<'_>],
        cols: &[End<'_>],
    ) -> Option<(String, patchbay::Side, u32)> {
        if self.selection_lost {
            return None;
        }
        let (input, strip) = match (self.sources.internal(), self.targets.internal()) {
            (true, false) => (false, rows.get(self.row)?),
            (false, true) => (true, cols.get(self.column)?),
            _ => return None,
        };
        let End::Strip(r, ch) = strip else {
            return None;
        };
        (!r.master).then(|| {
            (
                r.id.clone(),
                patchbay::Side {
                    input,
                    midi: self.midi,
                },
                *ch,
            )
        })
    }
    fn size(self, v: &Live) -> (usize, usize) {
        (
            ((v.dimensions.1 - 224.) / 24.).clamp(2., 24.) as usize,
            ((v.dimensions.0 - 342.) / 76.).clamp(2., 14.) as usize,
        )
    }
    pub(super) fn status(self, s: &State) -> Value {
        let rows = endpoints(s, self.sources, true, self.midi);
        let cols = endpoints(s, self.targets, false, self.midi);
        let mut info = json!(self);
        info["group_size"] = json!(1 << self.group);
        if let Some(old) = self.origin {
            info["replace_from"] = json!({"route":old.route.to_string(),"out":old.out,
                "target":old.target.to_string(),"in":old.input,"count":old.count});
        }
        info["sources_list"] = json!(rows.iter().map(|e| e.caption()).collect::<Vec<_>>());
        info["targets_list"] = json!(cols.iter().map(|e| e.caption()).collect::<Vec<_>>());
        if self.selection_lost {
            info["selection_lost"] = json!(true);
            info["connected"] = Value::Null;
            return info;
        }
        if let (Some(a), Some(b)) = (rows.get(self.row), cols.get(self.column)) {
            info["connected"] = json!(connection(*a, *b, self.midi).map(|p| p.0));
            info["remembered"] = json!(remembered(*a, *b, self.midi));
            if let Some(fx) = via_effect(*a, *b, self.midi) {
                info["via"] = json!({"slot":fx.slot,"uri":fx.uri,"value":fx.value});
            }
            for (key, end) in [("source", a), ("target", b)] {
                if let End::Strip(r, ch) = end {
                    info[key] = json!({"route":r.id,"channel":ch});
                }
            }
        }
        info
    }
    pub(super) fn from_args(s: &State, a: &Value, midi: bool) -> Result<Self, String> {
        let mut v: Self = serde_json::from_value(a.clone())
            .map_err(|_| crate::tr("Проверьте группы и номера портов"))?;
        v.midi = midi;
        if !v.sources.internal() && !v.targets.internal() {
            return Err(crate::tr("Выберите дорожки или шины хотя бы с одной стороны").into());
        }
        if v.row >= endpoints(s, v.sources, true, v.midi).len().max(1)
            || v.column >= endpoints(s, v.targets, false, v.midi).len().max(1)
        {
            return Err(crate::tr("Нет такой строки или колонки").into());
        }
        Ok(v)
    }
    fn bank(mut self, source: bool, b: Bank) -> Self {
        if source {
            self.sources = b;
            if !b.internal() && !self.targets.internal() {
                self.targets = Tracks
            }
        } else {
            self.targets = b;
            if !b.internal() && !self.sources.internal() {
                self.sources = Tracks
            }
        }
        if source || !b.internal() {
            self.origin = None;
        }
        if !self.sources.internal() || !self.targets.internal() {
            self.group = 0;
        }
        self.selection_lost = false;
        self.row = 0;
        self.column = 0;
        self
    }
    fn tabs(self, cx: &Context<Live>, source: bool) -> Div {
        let selected = if source { self.sources } else { self.targets };
        let mut line = pack().h(px(27.)).flex_none().child(
            label(
                if source {
                    crate::tr("Источники")
                } else {
                    crate::tr("Назначения")
                },
                INK,
            )
            .w(px(108.)),
        );
        for (i, (b, name)) in BANKS.iter().enumerate() {
            let next = self.bank(source, *b);
            line = line.child(tool(
                cx,
                ("grid-bank", i + if source { 0 } else { 4 }),
                crate::tr(name),
                *b == selected,
                move |v, _, _| v.connections(Some(next)),
            ));
        }
        line
    }
    pub(super) fn key(mut self, v: &mut Live, k: &Keystroke) {
        let Some(s) = v.state.as_ref() else { return };
        let rows = endpoints(s, self.sources, true, self.midi);
        let cols = endpoints(s, self.targets, false, self.midi);
        let (h, w) = self.size(v);
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if matches!(
            k.key.as_str(),
            "up" | "down" | "left" | "right" | "pageup" | "pagedown" | "home" | "end"
        ) {
            self.selection_lost = false;
        }
        let action = match k.key.as_str() {
            "a" | "ф" | "m" | "ь" if k.modifiers.alt && k.modifiers.shift => {
                let midi = matches!(k.key.as_str(), "m" | "ь");
                if midi != self.midi {
                    v.open_connections(midi)
                }
                return;
            }
            "up" => {
                self.row = step(self.row, rows.len(), -1);
                None
            }
            "down" => {
                self.row = step(self.row, rows.len(), 1);
                None
            }
            "left" => {
                self.column = step(self.column, cols.len(), -1);
                None
            }
            "right" => {
                self.column = step(self.column, cols.len(), 1);
                None
            }
            "pageup" | "pagedown" => {
                let d = if k.key == "pagedown" { 1 } else { -1 };
                if k.modifiers.shift {
                    self.column = step(self.column, cols.len(), d * w as isize)
                } else {
                    self.row = step(self.row, rows.len(), d * h as isize)
                }
                None
            }
            "home" => {
                self.row = 0;
                self.column = 0;
                None
            }
            "end" => {
                self.row = rows.len().saturating_sub(1);
                self.column = cols.len().saturating_sub(1);
                None
            }
            "enter" | "return" | "space"
                if !self.selection_lost
                    && !v.waiting
                    && (s.snap.session.transport.stopped || s.snap.session.transport.rolling)
                    && !s.snap.session.transport.record_enabled
                    && !s.snap.session.transport.exporting()
                    && s.punch.is_none() =>
            {
                rows.get(self.row)
                    .zip(cols.get(self.column))
                    .and_then(|(a, b)| connection(*a, *b, self.midi))
                    .map(|(_, a)| a)
            }
            "g" | "п" if !ctrl && !k.modifiers.alt => {
                if let Some((id, side, ch)) = self.bundle_target(&rows, &cols) {
                    v.open_bundles(id, side, ch);
                    return;
                }
                None
            }
            "f5" => Some(Action::Ports),
            "z" | "я" if ctrl => Some(if k.modifiers.shift {
                Action::Redo
            } else {
                Action::Undo
            }),
            "r" | "к" if ctrl => Some(Action::Redo),
            _ => None,
        };
        v.connections(Some(self));
        if let Some(cmd) = action {
            v.patch_selected(cmd, ctrl, k.modifiers.alt)
        }
    }
    pub(super) fn render(mut self, v: &Live, cx: &Context<Live>) -> Div {
        let Some(s) = &v.state else { return div() };
        let rows = endpoints(s, self.sources, true, self.midi);
        let cols = endpoints(s, self.targets, false, self.midi);
        self.row = step(self.row, rows.len(), 0);
        self.column = step(self.column, cols.len(), 0);
        let (h, w) = self.size(v);
        let rowpage = page(self.row, rows.len(), h);
        let colpage = page(self.column, cols.len(), w);
        let width = (244. + 76. * cols.len().min(w) as f32)
            .max(684.)
            .min(v.dimensions.0 - 12.);
        let height = (196. + 24. * rows.len().clamp(3, h.max(3)) as f32).min(v.dimensions.1 - 12.);
        let ready = (s.snap.session.transport.stopped || s.snap.session.transport.rolling)
            && !s.snap.session.transport.record_enabled
            && !s.snap.session.transport.exporting()
            && s.punch.is_none()
            && !v.waiting;
        let mut bar = pack().h(px(32.)).flex_none().child(v.dialog_caption(
            cx,
            if self.midi {
                crate::tr("MIDI-соединения")
            } else {
                crate::tr("Звуковые соединения")
            },
        ));
        for (i, (isrow, d, caption)) in [
            (true, -1, "↑"),
            (true, 1, "↓"),
            (false, -1, "←"),
            (false, 1, "→"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut next = self;
            next.selection_lost = false;
            if isrow {
                next.row = step(self.row, rows.len(), d * h as isize)
            } else {
                next.column = step(self.column, cols.len(), d * w as isize)
            }
            if (isrow && rows.len() > h) || (!isrow && cols.len() > w) {
                bar = bar.child(tool(
                    cx,
                    ("grid-page", i),
                    caption,
                    false,
                    move |v, _, _| v.connections(Some(next)),
                ));
            }
        }
        if self.sources.internal() && self.targets.internal() {
            let mut next = self;
            next.group = (self.group + 1) % 6;
            next.origin = None;
            bar = bar.child(tool(
                cx,
                "grid-count",
                crate::i18n::message("Каналов × {}", &[format_args!("{}", 1 << self.group)]),
                self.group != 0,
                move |v, _, _| v.connections(Some(next)),
            ));
        }
        if let Some((id, side, ch)) = self.bundle_target(&rows, &cols) {
            bar = bar.child(tool(
                cx,
                "grid-bundles",
                crate::tr("Группы… G"),
                false,
                move |v, _, _| v.open_bundles(id.clone(), side, ch),
            ));
        }
        bar = bar
            .child(tool(
                cx,
                "grid-refresh",
                crate::tr("Обновить   F5"),
                false,
                |v, _, _| v.send(Action::Ports),
            ))
            .child(v.dialog_close(cx, |v| v.connections(None)));
        let offset = v.dialog_offset(width, height, false);
        let mut body = stack()
            .absolute()
            .left(px((v.dimensions.0 - width) * 0.5) + offset.x)
            .top(px((v.dimensions.1 - height) * 0.5) + offset.y)
            .w(px(width))
            .h(px(height))
            .when(v.cinema(), |b| b.rounded(px(9.)))
            .occlude()
            .bg(dialog_style::raised(0x323336))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(0x161717))
            .px_2()
            .overflow_hidden()
            .child(bar)
            .child(self.tabs(cx, true))
            .child(self.tabs(cx, false));
        let mut head = pack().h(px(29.)).flex_none().child(
            label(
                crate::i18n::message(
                    "{} × {}     Выход → Вход",
                    &[
                        format_args!("{}", rows.len()),
                        format_args!("{}", cols.len()),
                    ],
                ),
                MUTED,
            )
            .pl_1()
            .w(px(220.))
            .flex_none(),
        );
        for j in colpage.clone() {
            let item = cols[j];
            head = head.child(
                label(item.caption(), INK)
                    .pl_1()
                    .w(px(76.))
                    .flex_none()
                    .truncate()
                    .border_b_2()
                    .border_color(rgb(item.color(s)))
                    .bg(if !self.selection_lost && j == self.column {
                        dialog_style::selected(0x506273)
                    } else {
                        dialog_style::button(0x3e4043)
                    }),
            );
        }
        body = body.child(head);
        for i in rowpage {
            let item = rows[i];
            let mut row = pack().flex_none().h(px(24.)).child(
                label(item.caption(), INK)
                    .pl_1()
                    .w(px(220.))
                    .flex_none()
                    .truncate()
                    .border_l_4()
                    .border_color(rgb(item.color(s)))
                    .bg(if !self.selection_lost && i == self.row {
                        dialog_style::selected(0x506273)
                    } else {
                        dialog_style::button(0x3e4043)
                    }),
            );
            for j in colpage.clone() {
                let pair = connection(item, cols[j], self.midi);
                let allowed = pair.is_some();
                let on = pair.as_ref().is_some_and(|p| p.0);
                let hint = !on && remembered(item, cols[j], self.midi);
                let mut next = self;
                next.row = i;
                next.column = j;
                next.selection_lost = false;
                let here = !self.selection_lost && (i, j) == (self.row, self.column);
                let bg = if on {
                    dialog_style::connected(0x27483a)
                } else if !allowed {
                    dialog_style::panel(0x303134)
                } else if !self.selection_lost && (i == self.row || j == self.column) {
                    dialog_style::selected(0x384550)
                } else {
                    dialog_style::entry(0x212326)
                };
                row = row.child(
                    div()
                        .flex()
                        .flex_none()
                        .w(px(76.))
                        .h(px(24.))
                        .justify_center()
                        .items_center()
                        .border_1()
                        .border_color(if here {
                            dialog_style::accent(0x92d0ef)
                        } else {
                            dialog_style::edge(0x343638)
                        })
                        .bg(bg)
                        .when(ready && allowed, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(dialog_style::hover(0x4d6374)))
                        })
                        .when(allowed, |d| {
                            d.child(
                                div()
                                    .size(px(if on {
                                        13.
                                    } else if hint {
                                        10.
                                    } else {
                                        6.
                                    }))
                                    .rounded_full()
                                    .bg(if on {
                                        dialog_style::mint(0x91dbad)
                                    } else if hint {
                                        rgb(0xe4b061)
                                    } else {
                                        dialog_style::quiet(0x686b70)
                                    }),
                            )
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.connections(Some(next));
                                if ready
                                    && !v.waiting
                                    && e.click_count == 1
                                    && let Some((_, a)) = pair.as_ref()
                                {
                                    v.patch_selected(
                                        a.clone(),
                                        e.modifiers.control,
                                        e.modifiers.alt,
                                    )
                                }
                                cx.notify()
                            }),
                        ),
                );
            }
            body = body.child(row)
        }
        let title = if self.selection_lost {
            crate::tr("Порт исчез. Выберите ячейку заново").into()
        } else if let (Some(a), Some(b)) = (rows.get(self.row), cols.get(self.column)) {
            let suffix = if remembered(*a, *b, self.midi)
                && matches!(connection(*a, *b, self.midi), Some((false, _)))
            {
                crate::tr("   ·   Сохранено, подключить вручную")
            } else {
                ""
            };
            if let Some(fx) = via_effect(*a, *b, self.midi) {
                crate::i18n::message(
                    "{}   →   ACE EQ {:+.1} дБ   →   {}{suffix}",
                    &[
                        format_args!("{}", a.caption()),
                        format_args!("{:+.1}", fx.value),
                        format_args!("{}", b.caption()),
                        format_args!("{suffix}"),
                    ],
                )
            } else {
                format!("{}     →     {}{suffix}", a.caption(), b.caption())
            }
        } else {
            crate::tr("В выбранных группах нет доступных портов").into()
        };
        let help = if !ready {
            if v.waiting {
                crate::tr("Обновляю подключения…")
            } else {
                crate::tr("Остановите транспорт для изменения связей")
            }
        } else if self.selection_lost {
            crate::tr("Выберите связь мышью или стрелками. Enter временно отключён")
        } else if self.origin.is_some() {
            crate::tr(
                "Alt + щелчок по новому входу в этой строке    ·    Esc закрывает матрицу без замены",
            )
        } else if self.sources.internal() && self.targets.internal() {
            crate::tr(
                "Щелчок или Enter    ·    Ctrl — пара    ·    Alt — заменить назначение    ·    Ctrl+Z — отменить",
            )
        } else if self.midi {
            crate::tr("Внешние MIDI-соединения действуют до закрытия проекта.")
        } else {
            crate::tr(
                "Внешние соединения действуют до закрытия проекта. Выход мастера выбирается на его полосе.",
            )
        };
        let title = if let Some(old) = self.origin {
            let name = s
                .music
                .console
                .iter()
                .find(|r| r.id == old.target.to_string())
                .map_or("?", |r| r.name.as_str());
            crate::i18n::message(
                "Заменить {name} / {} (×{})   ·   {title}",
                &[
                    format_args!("{name}"),
                    format_args!("{}", old.input + 1),
                    format_args!("{}", old.count),
                    format_args!("{title}"),
                ],
            )
        } else {
            title
        };
        body.child(label(title, INK).mt_2().truncate())
            .child(label(help, MUTED).mt_1().truncate())
            .child(label(v.status.clone(), MUTED).mt_1().truncate())
    }
}
#[cfg(test)]
mod tests {
    use super::{Apps, Devices, Grid, Tracks, complete, page, step, unique_group};
    #[test]
    fn infer_only_a_whole_unique_target_group() {
        let mut wires = vec![(0, "A".into(), 2), (1, "A".into(), 3), (0, "B".into(), 2)];
        assert_eq!(unique_group(&wires, 0, 1), None);
        assert_eq!(unique_group(&wires, 0, 2), Some(("A", 2)));
        assert!(!complete(&wires, 0, "B", 2, 2));
        wires.push((1, "B".into(), 3));
        assert_eq!(unique_group(&wires, 0, 2), None);
        assert_eq!(unique_group(&wires, 1, 2), None);
    }
    #[test]
    fn jack_selection_follows_names_and_never_uses_a_replacement_at_the_same_index() {
        use super::{End::External, follow_port};
        let old = [External("one:A"), External("two:A")];
        let inserted = [External("new:A"), External("one:A"), External("two:A")];
        assert_eq!(follow_port(&old, &inserted, 1), Some(2));
        assert_eq!(follow_port(&old, &inserted[..2], 1), None);
        assert_eq!(follow_port(&old, &[], 0), None);
    }

    #[test]
    fn empty_bank_only_focuses_a_single_saved_assignment() {
        let ports = ["New:in", "Monitor:in", "Print:in"];
        assert_eq!(super::only_match(&ports, |p| p == "Monitor:in"), Some(1));
        assert_eq!(super::only_match(&ports, |p| p == "Gone:in"), None);
        assert_eq!(super::only_match(&ports, |p| p.ends_with(":in")), None);
    }

    #[test]
    fn bounded_edges_and_ports_disappearing() {
        assert_eq!(page(77, 0, 9), 0..0);
        assert_eq!(page(77, 26, 9), 18..26);
        assert_eq!(page(9, 27, 9), 9..18);
        assert_eq!(step(0, 0, -1), 0);
        assert_eq!(step(14, 15, 12), 14);
        assert_eq!(step(14, 9, 0), 8);
        let grid = Grid::default().bank(false, Devices).bank(true, Apps);
        assert!(grid.targets == Tracks && grid.sources == Apps);
    }
}
