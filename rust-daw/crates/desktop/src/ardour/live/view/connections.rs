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
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Grid {
    #[serde(default)]
    midi: bool,
    sources: Bank,
    targets: Bank,
    row: usize,
    column: usize,
}
impl Default for Grid {
    fn default() -> Self {
        Self {
            midi: false,
            sources: Tracks,
            targets: Buses,
            row: 0,
            column: 0,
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

pub(super) fn remembered(a: End, b: End, midi: bool) -> bool {
    match (a, b) {
        (End::Strip(r, n), End::External(p)) | (End::External(p), End::Strip(r, n))
            if !r.master =>
        {
            r.port_hints.iter().any(|h| {
                h.input == matches!(a, End::External(_))
                    && h.midi == midi
                    && h.channel == n
                    && h.name == p
            })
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
fn page(index: usize, count: usize, visible: usize) -> std::ops::Range<usize> {
    let visible = visible.max(1);
    let from = index.min(count.saturating_sub(1)) / visible * visible;
    from..(from + visible).min(count)
}
fn step(index: usize, count: usize, by: isize) -> usize {
    index.saturating_add_signed(by).min(count.saturating_sub(1))
}
impl Grid {
    pub(super) fn initial(midi: bool) -> Self {
        Self {
            midi,
            targets: if midi { Tracks } else { Buses },
            ..Self::default()
        }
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
        info["sources_list"] = json!(rows.iter().map(|e| e.caption()).collect::<Vec<_>>());
        info["targets_list"] = json!(cols.iter().map(|e| e.caption()).collect::<Vec<_>>());
        if let (Some(a), Some(b)) = (rows.get(self.row), cols.get(self.column)) {
            info["connected"] = json!(connection(*a, *b, self.midi).map(|p| p.0));
            info["remembered"] = json!(remembered(*a, *b, self.midi));
            for (key, end) in [("source", a), ("target", b)] {
                if let End::Strip(r, ch) = end {
                    info[key] = json!({"route":r.id,"channel":ch});
                }
            }
        }
        info
    }
    pub(super) fn from_args(s: &State, a: &Value, midi: bool) -> Result<Self, String> {
        let mut v: Self =
            serde_json::from_value(a.clone()).map_err(|_| "Проверьте группы и номера портов")?;
        v.midi = midi;
        if !v.sources.internal() && !v.targets.internal() {
            return Err("Выберите дорожки или шины хотя бы с одной стороны".into());
        }
        if v.row >= endpoints(s, v.sources, true, v.midi).len().max(1)
            || v.column >= endpoints(s, v.targets, false, v.midi).len().max(1)
        {
            return Err("Нет такой строки или колонки".into());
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
        self.row = 0;
        self.column = 0;
        self
    }
    fn tabs(self, cx: &Context<Live>, source: bool) -> Div {
        let selected = if source { self.sources } else { self.targets };
        let mut line = pack().h(px(27.)).flex_none().child(
            label(
                if source {
                    "Источники"
                } else {
                    "Назначения"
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
                *name,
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
                if !v.waiting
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
            v.send(cmd)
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
                "MIDI-соединения"
            } else {
                "Звуковые соединения"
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
        bar = bar
            .child(tool(
                cx,
                "grid-refresh",
                "Обновить   F5",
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
                format!("{} × {}     Выход → Вход", rows.len(), cols.len()),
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
                    .bg(if j == self.column {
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
                    .bg(if i == self.row {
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
                let here = (i, j) == (self.row, self.column);
                let bg = if on {
                    dialog_style::connected(0x27483a)
                } else if !allowed {
                    dialog_style::panel(0x303134)
                } else if i == self.row || j == self.column {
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
                                    v.send(a.clone())
                                }
                                cx.notify()
                            }),
                        ),
                );
            }
            body = body.child(row)
        }
        let title = if let (Some(a), Some(b)) = (rows.get(self.row), cols.get(self.column)) {
            let suffix = if remembered(*a, *b, self.midi)
                && matches!(connection(*a, *b, self.midi), Some((false, _)))
            {
                "   ·   Сохранено, подключить вручную"
            } else {
                ""
            };
            format!("{}     →     {}{suffix}", a.caption(), b.caption())
        } else {
            "В выбранных группах нет доступных портов".into()
        };
        let help = if !ready {
            if v.waiting {
                "Обновляю подключения…"
            } else {
                "Остановите транспорт для изменения связей"
            }
        } else if self.sources.internal() && self.targets.internal() {
            "Щелчок или Enter меняет соединение    ·    Ctrl+Z отменяет    ·    Esc закрывает"
        } else if self.midi {
            "Внешние MIDI-соединения действуют до закрытия проекта."
        } else {
            "Внешние соединения действуют до закрытия проекта. Выход мастера выбирается на его полосе."
        };
        body.child(label(title, INK).mt_2().truncate())
            .child(label(help, MUTED).mt_1().truncate())
            .child(label(v.status.clone(), MUTED).mt_1().truncate())
    }
}
#[cfg(test)]
mod tests {
    use super::{Apps, Devices, Grid, Tracks, page, step};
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
