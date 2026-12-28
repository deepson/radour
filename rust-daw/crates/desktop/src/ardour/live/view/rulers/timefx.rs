// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-11. The duration is always derived from the first region's sample
//! count. Changing focus never introduces a second percentage rounding.
use super::*;

#[derive(Clone)]
pub(super) struct Panel {
    tracks: Vec<String>,
    ids: Vec<String>,
    revision: u64,
    length: i64,
    pitch: bool,
    fixed: bool,
    formants: bool,
    fields: [String; 3],
    focus: usize,
    replace: bool,
    error: Option<&'static str>,
}
fn decimal(s: &str) -> Option<f64> {
    s.trim()
        .replace(',', ".")
        .replace('−', "-")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}
fn percent(samples: i64, length: i64) -> String {
    format!("{:.5}", 100. * samples as f64 / length as f64).replace('.', ",")
}
impl Panel {
    fn select(&mut self, field: usize) {
        self.focus = field;
        self.replace = true;
        self.error = None;
    }
    fn duration(&self) -> Option<i64> {
        if self.pitch {
            return Some(self.length);
        }
        let n = self.fields[0].parse::<i64>().ok()?;
        (n >= 64 && (0.25..=4.).contains(&(n as f64 / self.length as f64))).then_some(n)
    }
    fn cents(&self) -> Option<f64> {
        if !self.pitch {
            return Some(0.);
        }
        let oct = self.fields[0].parse::<i32>().ok()?;
        let semi = self.fields[1].parse::<i32>().ok()?;
        let cents = decimal(&self.fields[2])?;
        let sum = f64::from(oct) * 1200. + f64::from(semi) * 100. + cents;
        (sum.abs() <= 2400. && cents.abs() <= 100.).then_some(sum)
    }
    fn sync(&mut self) {
        if self.pitch {
            return;
        }
        if self.focus == 1 {
            self.fields[0] = decimal(&self.fields[1])
                .filter(|p| (0.0..=10000.).contains(p))
                .map(|p| ((p * self.length as f64 / 100.).round() as i64).to_string())
                .unwrap_or_default();
        } else {
            self.fields[1] = self.fields[0]
                .parse::<i64>()
                .map(|n| percent(n, self.length))
                .unwrap_or_default();
        }
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let f = self.focus;
        let count = if self.pitch { 3 } else { 2 };
        self.error = None;
        match key {
            "tab" => self.select((f + if k.modifiers.shift { count - 1 } else { 1 }) % count),
            "space" => {
                if self.pitch {
                    self.formants = !self.formants
                } else {
                    self.fixed = !self.fixed
                }
            }
            "a" | "ф" if ctrl => self.replace = true,
            "up" | "down" => {
                let step = if key == "up" { 1. } else { -1. };
                let n = decimal(&self.fields[f]).unwrap_or_default() + step;
                self.fields[f] = n.to_string().replace('.', ",");
                self.replace = true;
                self.sync()
            }
            "backspace" | "delete" => {
                if self.replace {
                    self.fields[f].clear();
                } else {
                    self.fields[f].pop();
                }
                self.replace = false;
                self.sync()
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
                        self.fields[f].push_str(&s.replace('−', "-"));
                        self.replace = false;
                        self.sync()
                    }
                }
            }
        }
    }
    fn request(&mut self, revision: u64) -> Option<Action> {
        if revision != self.revision {
            self.error = Some(crate::tr("Выделение устарело. Откройте снова"));
            return None;
        }
        let Some(n) = self.duration() else {
            self.error = Some(crate::tr("25–400%, минимум 64 отсчёта"));
            return None;
        };
        let Some(cents) = self.cents() else {
            self.error = Some(crate::tr("До ±2 октав, сотые от −100 до 100"));
            return None;
        };
        Some(Action::Clip(
            json!({"op":"clip.timefx","tracks":self.tracks,"regions":self.ids,
           "length":n,"cents":cents,"formants":self.formants,"fixed_end":self.fixed}),
        ))
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let width = if self.pitch { 223. } else { 304. };
        let height = if self.pitch { 177. } else { 156. };
        let mut panel = stack()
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
            }))
            .child(
                pack()
                    .child(
                        label(
                            if self.pitch {
                                crate::tr("Высота тона")
                            } else {
                                crate::tr("Длительность")
                            },
                            INK,
                        )
                        .flex_1(),
                    )
                    .child(
                        label(
                            format!(
                                "× {}   {}",
                                self.ids.len(),
                                if self.pitch {
                                    "Rubber Band"
                                } else {
                                    "StaffPad"
                                }
                            ),
                            MUTED,
                        )
                        .text_size(px(10.)),
                    ),
            );
        let names: &[&str] = if self.pitch {
            &[
                crate::tr("Октавы"),
                crate::tr("Полутона"),
                crate::tr("Сотые"),
            ]
        } else {
            &[crate::tr("Длительность, отсч."), crate::tr("Проценты")]
        };
        for (i, title) in names.iter().enumerate() {
            let focused = i == self.focus;
            panel = panel.child(
                pack()
                    .h(px(20.))
                    .flex_none()
                    .child(label(*title, INK).flex_1().text_right().pr(px(6.)))
                    .child(
                        label(
                            self.fields[i].clone(),
                            if focused && self.replace {
                                0x161616
                            } else {
                                INK
                            },
                        )
                        .bg(if focused && self.replace {
                            rgb(0x7dc7dc)
                        } else {
                            dialog_style::entry(0x101010)
                        })
                        .border_1()
                        .border_color(if focused {
                            dialog_style::accent(0x80e9fa)
                        } else {
                            dialog_style::edge(0x232323)
                        })
                        .w(px(if self.pitch { 90. } else { 124. }))
                        .h(px(20.))
                        .px_1()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(p) = v.timefx_mut() {
                                    p.select(i);
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        let (flag, title) = if self.pitch {
            (self.formants, crate::tr("Сохранить форманты"))
        } else {
            (self.fixed, crate::tr("Зафиксировать конец"))
        };
        let hint = if self.pitch {
            self.cents()
                .map(|n| crate::i18n::message("{n:+.1} цента", &[format_args!("{n:+.1}")]))
        } else {
            self.duration().map(|n| {
                crate::i18n::message(
                    "{}  →  {n} отсч.",
                    &[format_args!("{}", self.length), format_args!("{n}")],
                )
            })
        };
        panel
            .child(
                label(format!("{}  {title}", if flag { "☑" } else { "☐" }), INK)
                    .h(px(20.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = v.timefx_mut() {
                                if p.pitch {
                                    p.formants = !p.formants;
                                } else {
                                    p.fixed = !p.fixed;
                                }
                            }
                            cx.notify();
                        }),
                    ),
            )
            .child(
                label(
                    self.error.map(str::to_owned).or(hint).unwrap_or_default(),
                    if self.error.is_some() { GOLD } else { MUTED },
                )
                .text_size(px(10.))
                .flex_1(),
            )
            .child(
                pack()
                    .h(px(22.))
                    .child(div().flex_1())
                    .child(btn(
                        cx,
                        "cancel-stretch",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.floating = None,
                    ))
                    .child(btn(
                        cx,
                        "apply-stretch",
                        if self.pitch {
                            crate::tr("Сдвиг")
                        } else {
                            crate::tr("Изменить")
                        },
                        false,
                        |v, _, _| v.apply_timefx(),
                    )),
            )
    }
}
impl Live {
    pub(in super::super) fn reverse_regions(&mut self) {
        let Some((tracks, regions)) = self.region_address() else {
            self.status = crate::tr("Выберите аудиорегионы").into();
            return;
        };
        self.send(Action::Clip(
            json!({"op":"clip.reverse","tracks":tracks,"regions":regions}),
        ));
    }
    pub(in super::super) fn open_timefx(&mut self, pitch: bool, target: Option<(i64, bool)>) {
        let Some((tracks, mut ids)) = self.region_address() else {
            self.status = crate::tr("Выберите аудиорегионы").into();
            return;
        };
        let Some((state, r, _)) = self.active_clip() else {
            return;
        };
        if let Some(i) = ids.iter().position(|k| k == &r.id) {
            ids.swap(0, i);
        }
        let (n, fixed) = target.unwrap_or((r.length, false));
        let fields = if pitch {
            ["0".into(), "0".into(), "0,0".into()]
        } else {
            [n.to_string(), percent(n, r.length), String::new()]
        };
        let p = Panel {
            tracks,
            ids,
            length: r.length,
            revision: state.snap.version.revision,
            pitch,
            fixed,
            formants: false,
            fields,
            focus: 0,
            replace: true,
            error: None,
        };
        let pos = self
            .pointer
            .unwrap_or_else(|| point(px(self.dimensions.0 * 0.5), px(self.dimensions.1 * 0.5)));
        self.float_at(Popup::TimeFx(Box::new(p)), pos, String::new());
    }
    fn timefx_mut(&mut self) -> Option<&mut Panel> {
        match &mut self.floating.as_mut()?.menu {
            Popup::TimeFx(p) => Some(p),
            _ => None,
        }
    }
    pub(super) fn apply_timefx(&mut self) {
        let Some(rev) = self.state.as_ref().map(|s| s.snap.version.revision) else {
            return;
        };
        if let Some(cmd) = self.timefx_mut().and_then(|p| p.request(rev)) {
            self.floating = None;
            self.send(cmd);
        }
    }
}
