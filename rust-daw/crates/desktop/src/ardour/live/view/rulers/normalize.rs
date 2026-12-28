// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-02. Peak target and optional ceilings applied to a snapshot of IDs.
use super::*;

#[derive(Clone, Copy)]
pub(in super::super) struct Levels {
    db: [f64; 3],
    enabled: [bool; 3],
    true_peak: bool,
    each: bool,
}
impl Default for Levels {
    fn default() -> Self {
        Self {
            db: [0., -9., -14.],
            enabled: [true, false, false],
            true_peak: false,
            each: true,
        }
    }
}
#[derive(Clone)]
pub(super) struct Panel {
    tracks: Vec<String>,
    ids: Vec<String>,
    settings: Levels,
    fields: [String; 3],
    focus: usize,
    replace: bool,
    error: Option<&'static str>,
}
const MIN: [f64; 3] = [-112., -112., -48.];
fn number(n: f64) -> String {
    format!("{n:.2}").replace('.', ",")
}
fn parse(s: &str, f: usize) -> Option<f64> {
    let n = s
        .trim()
        .replace(',', ".")
        .replace('−', "-")
        .parse::<f64>()
        .ok()?;
    (MIN[f]..=0.)
        .contains(&n)
        .then_some((n * 100.).round() / 100.)
}
impl Panel {
    fn select(&mut self, f: usize) {
        self.focus = f;
        self.replace = true;
        self.error = None;
    }
    fn toggle(&mut self, i: usize) {
        if i == 0 {
            self.settings.true_peak = !self.settings.true_peak;
        } else {
            self.settings.enabled[i] = !self.settings.enabled[i];
            self.select(if self.settings.enabled[i] { i } else { 0 });
        }
    }
    fn value(&mut self) -> Option<(Levels, Action)> {
        let mut lv = self.settings;
        for i in 0..3 {
            if lv.enabled[i] {
                let Some(db) = parse(&self.fields[i], i) else {
                    self.select(i);
                    self.error = Some(if i == 2 {
                        crate::tr("LUFS от −48 до 0")
                    } else {
                        crate::tr("Уровень от −112 до 0 дБ")
                    });
                    return None;
                };
                lv.db[i] = db;
            }
        }
        let cmd = json!({"op":"clip.normalize","tracks":self.tracks,"regions":self.ids,
            "each":lv.each || self.ids.len()==1,"true_peak":lv.true_peak,"peak":lv.db[0],
            "rms":lv.db[1],"use_rms":lv.enabled[1],"lufs":lv.db[2],"use_lufs":lv.enabled[2]});
        Some((lv, Action::Clip(cmd)))
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let f = self.focus;
        self.error = None;
        match key {
            "tab" => {
                let mut next = f;
                loop {
                    next = (next + if k.modifiers.shift { 2 } else { 1 }) % 3;
                    if self.settings.enabled[next] {
                        break;
                    }
                }
                self.select(next);
            }
            "a" | "ф" if ctrl => self.replace = true,
            "space" if self.ids.len() > 1 => self.settings.each = !self.settings.each,
            "up" | "down" => {
                let step = if k.modifiers.shift { 1. } else { 0.1 };
                let delta = if key == "up" { step } else { -step };
                let n = parse(&self.fields[f], f).unwrap_or(self.settings.db[f]);
                self.fields[f] = number((n + delta).clamp(MIN[f], 0.));
                self.replace = true;
            }
            "backspace" | "delete" => {
                if self.replace {
                    self.fields[f].clear();
                } else {
                    self.fields[f].pop();
                }
                self.replace = false;
            }
            _ => {
                let s = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()))
                };
                if let Some(s) = s
                    && !s.is_empty()
                    && s.len() <= 16
                    && s.chars().all(|c| c.is_ascii_digit() || "-−+,.".contains(c))
                {
                    if self.replace {
                        self.fields[f].clear();
                    }
                    if self.fields[f].len() + s.len() <= 16 {
                        self.fields[f].push_str(&s);
                    }
                    self.replace = false;
                }
            }
        }
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let multi = self.ids.len() > 1;
        let width = if multi { 405. } else { 309. };
        let height = if multi { 169. } else { 125. };
        let mut box_ui = stack()
            .absolute()
            .occlude()
            .left(px(
                (f.x - width * 0.5).clamp(0., (v.dimensions.0 - width).max(0.))
            ))
            .top(px(
                (f.y - height * 0.5).clamp(0., (v.dimensions.1 - height).max(0.))
            ))
            .w(px(width))
            .h(px(height))
            .p(px(7.))
            .gap(px(2.))
            .bg(dialog_style::raised(0x3c3c3c))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(0x292929))
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }));
        for (i, title) in [
            crate::tr("Нормировать до"),
            crate::tr("Ограничить RMS значением"),
            crate::tr("Ограничить LUFS значением"),
        ]
        .into_iter()
        .enumerate()
        {
            let enabled = self.settings.enabled[i];
            let focused = i == self.focus;
            let unit = match i {
                2 => "LUFS",
                0 if self.settings.true_peak => "dBTP  ▾",
                0 => "dBFS  ▾",
                _ => "dBFS",
            };
            let name = if i == 0 {
                title.to_owned()
            } else {
                format!("{}  {title}", if enabled { "☑" } else { "☐" })
            };
            let toggle =
                move |v: &mut Live, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Live>| {
                    cx.stop_propagation();
                    if let Some(p) = v.levels_mut() {
                        p.toggle(i);
                    }
                    cx.notify()
                };
            box_ui = box_ui.child(
                pack()
                    .h(px(20.))
                    .flex_none()
                    .child(
                        label(name, INK)
                            .flex_1()
                            .text_size(px(11.))
                            .when(i == 0, |d| d.text_right())
                            .when(i > 0, |d| {
                                d.cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, cx.listener(toggle))
                            }),
                    )
                    .child(
                        label(
                            format!("{}{}", self.fields[i], if focused { "▏" } else { "" }),
                            if enabled { INK } else { MUTED },
                        )
                        .text_size(px(11.))
                        .w(px(52.))
                        .px_1()
                        .overflow_hidden()
                        .bg(rgb(if focused && self.replace {
                            0x395f79
                        } else if enabled {
                            BLACK
                        } else {
                            0x373737
                        }))
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(p) = v.levels_mut() {
                                    p.settings.enabled[i] = true;
                                    p.select(i);
                                    if e.click_count > 1 {
                                        p.replace = true;
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(field(unit).text_size(px(11.)).w(px(53.)).when(i == 0, |d| {
                        d.cursor_pointer()
                            .on_mouse_down(MouseButton::Left, cx.listener(toggle))
                    })),
            );
        }
        if multi {
            for (each, name) in [
                (
                    true,
                    crate::tr("Нормировать каждую область по её пиковому значению"),
                ),
                (
                    false,
                    crate::tr("Нормировать по пиковому значению всех областей"),
                ),
            ] {
                box_ui = box_ui.child(
                    label(
                        format!(
                            "{}  {name}",
                            if each == self.settings.each {
                                "◉"
                            } else {
                                "○"
                            }
                        ),
                        INK,
                    )
                    .h(px(20.))
                    .text_size(px(11.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = v.levels_mut() {
                                p.settings.each = each;
                            }
                            cx.notify()
                        }),
                    ),
                );
            }
        }
        box_ui.child(div().flex_1()).child(
            pack()
                .h(px(22.))
                .child(
                    label(self.error.unwrap_or(""), GOLD)
                        .flex_1()
                        .text_size(px(10.)),
                )
                .child(btn(
                    cx,
                    "cancel-levels",
                    crate::tr("Отмена"),
                    false,
                    |v, _, _| v.floating = None,
                ))
                .child(btn(
                    cx,
                    "apply-levels",
                    crate::tr("Нормировать"),
                    false,
                    |v, _, _| v.apply_level_targets(),
                )),
        )
    }
}
impl Live {
    pub(in super::super) fn level_targets(&mut self) {
        let Some((tracks, ids)) = self.region_address() else {
            self.status = crate::tr("Выберите регионы для нормализации").into();
            return;
        };
        let settings = self.normal_levels;
        let panel = Panel {
            tracks,
            ids,
            settings,
            fields: settings.db.map(number),
            focus: 0,
            replace: true,
            error: None,
        };
        let at = self
            .pointer
            .unwrap_or_else(|| point(px(self.dimensions.0 / 2.), px(self.dimensions.1 / 2.)));
        self.float_at(Popup::Normalize(Box::new(panel)), at, String::new());
    }
    fn levels_mut(&mut self) -> Option<&mut Panel> {
        match &mut self.floating.as_mut()?.menu {
            Popup::Normalize(p) => Some(p),
            _ => None,
        }
    }
    pub(super) fn apply_level_targets(&mut self) {
        if let Some((settings, cmd)) = self.levels_mut().and_then(Panel::value) {
            self.normal_levels = settings;
            self.floating = None;
            self.send(cmd);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{number, parse};
    #[test]
    fn level_entry() {
        assert_eq!(parse("−3,5", 0), Some(-3.5));
        assert_eq!(parse("-112", 1), Some(-112.));
        assert_eq!(parse("-48.01", 2), None);
        assert_eq!(parse("0.01", 0), None);
        assert_eq!(parse("NaN", 2), None);
        assert_eq!(number(-19.1), "-19,10");
    }
}
