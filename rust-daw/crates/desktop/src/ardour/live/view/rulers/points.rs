// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-04. The graphical editor and the numeric form share native control
// IDs. A time-only edit must not round-trip the displayed decimal level.
use super::*;

#[derive(Clone)]
pub(super) struct Editor {
    target: Value,
    label: String,
    ticks: Vec<i64>,
    range: (usize, usize),
    index: usize,
    gain: bool,
    integer: bool,
    limits: (f64, f64),
    offset: i64,
    length: i64,
    fields: [String; 2],
    editing: bool,
    multiple: bool,
    field: usize,
    replace: bool,
    write: bool,
    error: Option<String>,
}

fn decimal(n: f64, gain: bool) -> String {
    if gain && n == 0. {
        return "-inf".into();
    }
    let v = if gain { 20. * n.log10() } else { n };
    format!("{v:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .replace('.', ",")
}

fn parse(text: &str, gain: bool) -> Option<f64> {
    let v = text.trim().replace(',', ".").replace('−', "-");
    if gain && matches!(v.as_str(), "-inf" | "-∞") {
        return Some(0.);
    }
    let n = v.parse::<f64>().ok().filter(|n| n.is_finite())?;
    let raw = if gain { 10f64.powf(n / 20.) } else { n };
    raw.is_finite().then_some(raw)
}

impl Editor {
    fn bounds(&self) -> (usize, usize) {
        if self.multiple {
            self.range
        } else {
            (self.index, self.index)
        }
    }
    fn anchor(&self, i: usize) -> bool {
        self.target["op"] == "clip.points" && (i == 0 || i + 1 == self.ticks.len())
    }
    fn removable(&self) -> bool {
        !self.anchor(self.index)
            && (self.target["op"] != "automation.points" || self.ticks.len() > 1)
    }
    fn action(&self, remove: bool) -> Result<Action, String> {
        let mut a = self.target.clone();
        let k = self.ticks[self.index];
        a["from"] = json!(k);
        let route = a["op"] == "console.curve_values";
        if remove {
            if !self.removable() {
                return Err(crate::tr("Крайняя точка закреплена").into());
            }
            a["op"] = json!(match a["op"].as_str() {
                Some("clip.points") => "clip.remove_point",
                Some("automation.points") => "automation.remove_point",
                _ => "console.curve_remove",
            });
        } else {
            let at = self.fields[1]
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|t| *t >= self.offset && *t <= self.offset + self.length)
                .ok_or(crate::tr("Позиция вне границ"))?
                - self.offset;
            let (lo, hi) = self.bounds();
            let delta = at - k;
            let first = self.ticks[lo];
            let last = self.ticks[hi];
            if delta != 0 && (self.anchor(lo) || self.anchor(hi)) {
                return Err(crate::tr("Крайняя точка закреплена").into());
            }
            if first + delta < 0
                || last + delta > self.length
                || (lo > 0 && self.ticks[lo - 1] >= first + delta)
                || self.ticks.get(hi + 1).is_some_and(|t| *t <= last + delta)
            {
                return Err(crate::tr("Выход за край или соседнюю точку").into());
            }
            let value = if self.write {
                parse(&self.fields[0], self.gain)
                    .filter(|n| {
                        *n >= self.limits.0
                            && *n <= self.limits.1
                            && (!self.integer || n.fract() == 0.)
                    })
                    .ok_or_else(|| {
                        crate::i18n::message(
                            "Допустимо {} … {}{}",
                            &[
                                format_args!("{}", decimal(self.limits.0, self.gain)),
                                format_args!("{}", decimal(self.limits.1, self.gain)),
                                format_args!(
                                    "{}",
                                    if self.integer {
                                        crate::tr(" · целое")
                                    } else {
                                        ""
                                    }
                                ),
                            ],
                        )
                    })?
            } else {
                0.
            };
            if !self.write && delta == 0 {
                return Err(crate::tr("Нет изменений").into());
            }
            a["first"] = json!(first);
            a["last"] = json!(last);
            a["at"] = json!(at);
            a["write"] = json!(self.write);
            a["value"] = json!(value);
        }
        Ok(if route {
            Action::Console(a)
        } else {
            Action::Clip(a)
        })
    }
    fn focus(&mut self, field: usize) {
        self.field = field;
        self.replace = true;
        self.error = None;
    }
    fn run(&mut self, remove: bool) -> Option<Action> {
        if !self.editing && !remove {
            self.editing = true;
            return None;
        }
        match self.action(remove) {
            Ok(a) => Some(a),
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) -> Option<Action> {
        let key = k.key.as_str();
        if matches!(key, "return" | "enter") {
            return self.run(false);
        }
        if !self.editing {
            return if key == "delete" {
                self.run(true)
            } else {
                None
            };
        }
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let f = self.field;
        self.error = None;
        match key {
            "tab" => self.focus(1 - f),
            "space" if self.range.0 != self.range.1 => self.multiple = !self.multiple,
            "a" | "ф" if ctrl => self.replace = true,
            "up" | "down" if f == 1 => {
                if let Ok(v) = self.fields[1].parse::<i64>() {
                    self.fields[1] = v
                        .saturating_add(if key == "up" { 1 } else { -1 })
                        .to_string();
                }
            }
            "delete" | "backspace" => {
                if self.replace {
                    self.fields[f].clear();
                } else {
                    self.fields[f].pop();
                }
                self.write |= f == 0;
                self.replace = false;
            }
            _ => {
                let text = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()))
                }?;
                if !text.is_empty()
                    && text.len() <= 32
                    && text
                        .chars()
                        .all(|c| c.is_ascii_digit() || (f == 0 && ".,-+−infe∞".contains(c)))
                {
                    if self.replace {
                        self.fields[f].clear();
                    }
                    if self.fields[f].len() + text.len() <= 32 {
                        self.fields[f].push_str(&text);
                    }
                    self.write |= f == 0;
                    self.replace = false;
                }
            }
        }
        None
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let (w, h) = if self.editing {
            (254., 164.)
        } else {
            (95., 50.)
        };
        let mut box_ui = stack()
            .absolute()
            .left(px((f.x - if self.editing { w / 2. } else { 0. })
                .clamp(0., (v.dimensions.0 - w).max(0.))))
            .top(px(
                (f.y - if self.editing { 22. } else { 0. }).clamp(0., (v.dimensions.1 - h).max(0.))
            ))
            .w(px(w))
            .p_1()
            .gap(px(2.))
            .bg(dialog_style::raised(0x393939))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }));
        if !self.editing {
            for (name, remove) in [(crate::tr("Изменить"), false), (crate::tr("Удалить"), true)]
            {
                let enabled = !remove || self.removable();
                box_ui = box_ui.child(
                    row()
                        .h(px(19.))
                        .pl_2()
                        .text_size(px(12.))
                        .text_color(if enabled {
                            rgb(surface(INK))
                        } else {
                            rgb(surface(MUTED))
                        })
                        .child(name)
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(dialog_style::hover(0x505456)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        v.node_apply(remove);
                                        cx.notify();
                                    }),
                                )
                        }),
                );
            }
            return box_ui;
        }
        box_ui = box_ui.child(label(self.label.clone(), GOLD).h(px(19.)).truncate());
        for (i, title) in [
            if self.gain {
                crate::tr("Уровень, дБ")
            } else {
                crate::tr("Значение")
            },
            crate::tr("Отсчёт сессии"),
        ]
        .iter()
        .enumerate()
        {
            let focus = i == self.field;
            box_ui = box_ui.child(
                pack()
                    .h(px(23.))
                    .px_1()
                    .child(label(*title, INK).w(px(100.)).text_size(px(12.)))
                    .child(
                        label(
                            format!("{}{}", self.fields[i], if focus { "▏" } else { "" }),
                            INK,
                        )
                        .bg(if focus && self.replace {
                            dialog_style::selected(0x395f79)
                        } else {
                            dialog_style::entry(BLACK)
                        })
                        .px_1()
                        .text_size(px(12.))
                        .flex_1()
                        .overflow_hidden(),
                    )
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = v.node_mut() {
                                p.focus(i);
                                p.replace = e.click_count == 2 || !focus;
                            }
                            cx.notify()
                        }),
                    ),
            );
        }
        let n = self.range.1 + 1 - self.range.0;
        box_ui
            .when(n > 1, |b| {
                b.child(
                    tool(
                        cx,
                        "node-group",
                        crate::i18n::message(
                            "{}  Для точек в выделении · {n}",
                            &[
                                format_args!("{}", if self.multiple { "✓" } else { " " }),
                                format_args!("{n}"),
                            ],
                        ),
                        self.multiple,
                        move |v, _, cx| {
                            if n > 1
                                && let Some(p) = v.node_mut()
                            {
                                p.multiple = !p.multiple;
                                cx.notify()
                            }
                        },
                    )
                    .w_full()
                    .text_size(px(11.)),
                )
            })
            .child(
                label(
                    self.error.clone().unwrap_or_else(|| {
                        crate::tr("Tab  Поле      ↑ ↓  Отсчёт      Esc  Отмена").into()
                    }),
                    if self.error.is_some() {
                        0xff9a87
                    } else {
                        MUTED
                    },
                )
                .truncate()
                .h(px(18.))
                .text_size(px(11.)),
            )
            .child(
                pack()
                    .child(
                        tool(
                            cx,
                            "node-cancel",
                            crate::tr("Отмена"),
                            false,
                            |v, _, _| v.floating = None,
                        )
                        .flex_1(),
                    )
                    .child(
                        tool(
                            cx,
                            "node-apply",
                            crate::tr("Применить"),
                            true,
                            |v, _, _| v.node_apply(false),
                        )
                        .flex_1(),
                    ),
            )
    }
}

impl Live {
    fn node_mut(&mut self) -> Option<&mut Editor> {
        if let Popup::Point(p) = &mut self.floating.as_mut()?.menu {
            Some(p)
        } else {
            None
        }
    }
    fn node_apply(&mut self, remove: bool) {
        if let Some(action) = self.node_mut().and_then(|p| p.run(remove)) {
            self.floating = None;
            self.send(action);
        }
    }
}

// Defer double-click activation until release. A second press can be
// the start of a drag, especially right after drawing a new point.
#[derive(Clone)]
pub(in super::super) struct Pending(Box<Editor>, Point<Pixels>, bool);
impl Pending {
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn new(
        target: Value,
        label: String,
        ticks: Vec<i64>,
        i: usize,
        value: f64,
        limits: (f64, f64),
        gain: bool,
        integer: bool,
        offset: i64,
        length: i64,
        range: Option<(i64, i64)>,
        e: &MouseDownEvent,
    ) -> Self {
        let t = ticks[i];
        let range = range
            .filter(|(a, b)| (*a..*b).contains(&(offset + t)))
            .map(|(a, b)| {
                (
                    ticks.partition_point(|p| offset + *p < a),
                    ticks.partition_point(|p| offset + *p < b) - 1,
                )
            })
            .unwrap_or((i, i));
        let p = Editor {
            target,
            label,
            ticks,
            index: i,
            gain,
            integer,
            limits,
            offset,
            length,
            fields: [decimal(value, gain), (t + offset).to_string()],
            editing: e.button == MouseButton::Left,
            multiple: range.0 != range.1,
            range,
            field: 0,
            replace: true,
            write: false,
            error: None,
        };
        Self(
            Box::new(p),
            e.position,
            e.button == MouseButton::Right && e.modifiers.shift,
        )
    }
    pub(in super::super) fn present(self, v: &mut Live) {
        if self.2 {
            if let Ok(a) = self.0.action(true) {
                v.send(a);
            }
        } else {
            v.float_at(Popup::Point(self.0), self.1, String::new());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    #[test]
    fn exact_decimal_and_gain() {
        assert_eq!(parse("0,375", false), Some(0.375));
        assert_eq!(parse("-∞", true), Some(0.));
        assert_eq!(parse("−6.020599913279624", true), Some(0.5));
        assert_eq!(parse("NaN", false), None);
        assert!(parse("1e999", true).is_none());
    }
}

// Drag constraints as in GTK Ardour 9.8 (GPL-2.0-or-later).
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_drag.cc#L536-L575
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_drag.cc#L4865-L4905
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Axis {
    Both,
    First,
    Level,
    Time,
    Fine,
}
impl Axis {
    pub(in super::super) fn new(e: &MouseDownEvent, lock: bool) -> Self {
        let middle = e.button == MouseButton::Middle;
        if lock {
            if middle { Self::Both } else { Self::Level }
        } else if middle {
            if e.modifiers.shift {
                Self::Time
            } else {
                Self::Level
            }
        } else if e.modifiers.shift {
            Self::First
        } else if (e.modifiers.control || e.modifiers.platform) && e.modifiers.alt {
            Self::Fine
        } else {
            Self::Both
        }
    }
    pub(in super::super) fn motion(&mut self, dx: f32, dy: f32) {
        if *self == Self::First && dx.abs().max(dy.abs()) >= 1.5 {
            *self = if dx.abs() >= dy.abs() {
                Self::Time
            } else {
                Self::Level
            };
        }
    }
    pub(in super::super) fn level(self, old: f64, dy: f32, h: f32) -> f64 {
        let scale = match self {
            Self::Time => 0.,
            Self::Fine => 0.1,
            _ => 1.,
        };
        (old - scale * f64::from(dy) / f64::from(h.max(1.))).clamp(0., 1.)
    }
}

#[cfg(test)]
mod constraint_tests {
    use super::Axis;
    #[test]
    fn first_direction_sticks() {
        let mut a = Axis::First;
        a.motion(1., 0.5);
        assert_eq!(a, Axis::First);
        a.motion(20., 3.);
        a.motion(2., 40.);
        assert_eq!(a, Axis::Time);
        assert_eq!(a.level(0.375, 40., 50.), 0.375);
        let mut b = Axis::First;
        b.motion(-2., 8.);
        assert_eq!(b, Axis::Level);
        assert!((b.level(0.625, 12.5, 51.5) - 0.38228154).abs() < 1e-7);
        assert!((Axis::Fine.level(0.625, 12.5, 51.5) - 0.60072816).abs() < 1e-7);
    }
}
