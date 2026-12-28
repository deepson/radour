// SPDX-License-Identifier: GPL-3.0-or-later
//! TIME-10. One exact duration for the toolbar clock, shortcuts and scripting.
//! The displayed unit is only a projection. Do not quantize when switching it.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(in super::super) enum Unit {
    #[default]
    Timecode,
    Samples,
    Milliseconds,
    Seconds,
    Frames,
}
const UNITS: [(Unit, &str); 5] = [
    (Unit::Timecode, "Тайм-код"),
    (Unit::Samples, "Сэмплы"),
    (Unit::Milliseconds, "мс"),
    (Unit::Seconds, "с"),
    (Unit::Frames, "Кадры"),
];

impl Unit {
    fn size(self, a: Axis) -> f64 {
        match self {
            Self::Samples => 1.,
            Self::Seconds => a.rate as f64,
            Self::Milliseconds => a.rate as f64 / 1000.,
            Self::Frames | Self::Timecode => a.step(Grid::Frame).period,
        }
    }
    fn text(self, n: u32, a: Axis) -> String {
        if self == Self::Timecode {
            return Axis { offset: 0, ..a }.timecode(n.into());
        }
        let text = format!("{:.6}", f64::from(n) / self.size(a));
        text.trim_end_matches('0')
            .trim_end_matches('.')
            .replace('.', ",")
    }
    fn read(self, text: &str, a: Axis) -> Option<u32> {
        let number = if self == Self::Timecode {
            let code = text.trim().replace(';', ":");
            let parts: Vec<_> = code
                .split(':')
                .map(str::parse::<u32>)
                .collect::<Result<_, _>>()
                .ok()?;
            let [h, m, s, f]: [u32; 4] = parts.try_into().ok()?;
            let nominal = a.fps.round() as u64;
            if m >= 60 || s >= 60 || u64::from(f) >= nominal || h > 9999 {
                return None;
            }
            let minutes = u64::from(h) * 60 + u64::from(m);
            if a.drop && !minutes.is_multiple_of(10) && s == 0 && f < 2 {
                return None;
            }
            let count = (minutes * 60 + u64::from(s)) * nominal + u64::from(f);
            let dropped = if a.drop {
                2 * (minutes - minutes / 10)
            } else {
                0
            };
            count.checked_sub(dropped)? as f64
        } else {
            let value = text.trim().replace(',', ".").parse::<f64>().ok()?;
            if self == Self::Samples && value.fract() != 0. {
                return None;
            }
            value
        };
        let samples = (number * self.size(a)).round();
        (1.0..=f64::from(u32::MAX))
            .contains(&samples)
            .then_some(samples as u32)
    }
}
impl Timing {
    pub(in super::super) fn nudge_samples(self, rate: u32) -> u32 {
        if self.nudge == 0 {
            rate.saturating_mul(5)
        } else {
            self.nudge
        }
    }
}
#[derive(Clone)]
pub(super) struct Panel {
    axis: Axis,
    unit: Unit,
    base: u32,
    input: Option<String>,
    latency: u32,
}
impl Panel {
    fn number(&self) -> Option<u32> {
        self.input
            .as_ref()
            .map_or(Some(self.base), |s| self.unit.read(s, self.axis))
    }
    fn switch(&mut self, unit: Unit) {
        if let Some(n) = self.number() {
            self.base = n;
        }
        self.unit = unit;
        self.input = None;
    }
    fn step(&mut self, forward: bool, large: bool) {
        let by = (self.unit.size(self.axis) * if large { 10. } else { 1. })
            .round()
            .max(1.) as u32;
        let old = self.number().unwrap_or(self.base);
        self.base = if forward {
            old.saturating_add(by)
        } else {
            old.saturating_sub(by).max(1)
        };
        self.input = None;
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        match key {
            "tab" => {
                let at = UNITS
                    .iter()
                    .position(|u| u.0 == self.unit)
                    .unwrap_or_default();
                self.switch(UNITS[(at + if k.modifiers.shift { 4 } else { 1 }) % 5].0);
            }
            "up" | "down" => self.step(key == "up", k.modifiers.shift),
            "backspace" | "delete" => {
                self.input.get_or_insert_default().pop();
            }
            "a" | "ф" if ctrl => self.input = None,
            _ => {
                let text = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else {
                    k.key_char.clone().or_else(|| Some(key.into()))
                };
                if let Some(text) = text
                    && text.len() <= 24
                    && text
                        .chars()
                        .all(|c| c.is_ascii_digit() || ":;., ".contains(c))
                {
                    let buffer = self.input.get_or_insert_default();
                    if buffer.len() + text.len() <= 24 {
                        buffer.push_str(&text)
                    }
                }
            }
        }
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let number = self.number();
        let info = number.map_or_else(
            || crate::tr("Введите положительный шаг").to_owned(),
            |n| {
                crate::i18n::message(
                    "{} сэмп.   ·   {:.3} мс",
                    &[
                        format_args!("{}", n),
                        format_args!("{:.3}", 1000. * f64::from(n) / self.axis.rate as f64),
                    ],
                )
                .replace('.', ",")
            },
        );
        let mut units = row().h(px(24.)).gap(px(2.));
        for (i, &(unit, name)) in UNITS.iter().enumerate() {
            units = units.child(
                btn(
                    cx,
                    ("nudge-unit", i),
                    crate::tr(name),
                    self.unit == unit,
                    move |v, _, _| {
                        if let Some(p) = v.nudge_edit() {
                            p.switch(unit)
                        }
                    },
                )
                .px_1()
                .h(px(21.)),
            );
        }
        let mut presets = row().h(px(24.)).gap(px(2.));
        for (i, (name, n)) in [
            (crate::tr("1 сэмп."), 1),
            (crate::tr("10 мс"), (self.axis.rate / 100) as u32),
            (crate::tr("5 с"), self.axis.rate as u32 * 5),
            (crate::tr("Задержка"), self.latency),
        ]
        .into_iter()
        .enumerate()
        {
            presets = presets.child(
                btn(cx, ("nudge-preset", i), name, false, move |v, _, _| {
                    if n > 0
                        && let Some(p) = v.nudge_edit()
                    {
                        p.base = n;
                        p.unit = if i == 2 {
                            Unit::Timecode
                        } else {
                            Unit::Samples
                        };
                        p.input = None
                    }
                })
                .h(px(21.))
                .px_1()
                .when(n == 0, |b| b.opacity(0.4)),
            );
        }
        let text = self
            .input
            .as_ref()
            .map_or_else(|| self.unit.text(self.base, self.axis), |s| format!("{s}▏"));
        stack()
            .absolute()
            .left(px(f.x.clamp(1., (v.dimensions.0 - 291.).max(1.))))
            .top(px(f.y.clamp(1., (v.dimensions.1 - 172.).max(1.))))
            .w(px(288.))
            .p_1()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
            .child(label(crate::tr("Шаг сдвига    ·    Alt+N"), INK).h(px(20.)))
            .child(units)
            .child(
                label(text, if number.is_some() { GREEN } else { RED })
                    .text_center()
                    .bg(dialog_style::entry(BLACK))
                    .h(px(23.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            if let Some(p) = v.nudge_edit() {
                                p.input = None;
                            }
                            cx.notify();
                        }),
                    ),
            )
            .child(
                label(info, MUTED)
                    .h(px(19.))
                    .text_center()
                    .text_size(px(11.)),
            )
            .child(presets)
            .child(
                row()
                    .justify_end()
                    .h(px(25.))
                    .child(
                        btn(
                            cx,
                            "cancel-nudge",
                            crate::tr("Отмена"),
                            false,
                            |v, _, _| v.floating = None,
                        )
                        .h(px(21.)),
                    )
                    .child(
                        btn(
                            cx,
                            "accept-nudge",
                            crate::tr("Применить"),
                            false,
                            |v, _, _| v.apply_nudge(),
                        )
                        .h(px(21.)),
                    ),
            )
    }
}

impl Live {
    fn nudge_edit(&mut self) -> Option<&mut Panel> {
        if let Popup::Nudge(p) = &mut self.floating.as_mut()?.menu {
            Some(p)
        } else {
            None
        }
    }
    pub(super) fn apply_nudge(&mut self) {
        let Some(p) = self.nudge_edit() else { return };
        let Some(n) = p.number() else { return };
        let unit = p.unit;
        self.change(|p| {
            p.timing.nudge = n;
            p.timing.nudge_unit = unit
        });
    }
    fn open_nudge(&mut self, at: Point<Pixels>) {
        let Some(s) = self.state.as_ref() else { return };
        let t = self.views.current.timing;
        let axis = Axis::new(&s.music, s.model.rate);
        let latency = s
            .snap
            .session
            .transport
            .analysis
            .as_ref()
            .map_or(0, |a| a.output_latency);
        self.float_at(
            Popup::Nudge(Panel {
                axis,
                latency,
                unit: t.nudge_unit,
                base: t.nudge_samples(s.model.rate),
                input: None,
            }),
            at,
            String::new(),
        );
    }
    pub(super) fn nudge_clock(&self, cx: &Context<Live>, s: &State, t: Timing) -> Div {
        let axis = Axis::new(&s.music, s.model.rate);
        let value = t.nudge_unit.text(t.nudge_samples(s.model.rate), axis);
        let unit = match t.nudge_unit {
            Unit::Timecode => "",
            Unit::Frames => crate::tr(" к"),
            Unit::Samples => crate::tr(" сэмп."),
            Unit::Milliseconds => crate::tr(" мс"),
            Unit::Seconds => crate::tr(" с"),
        };
        let mut clock = label(format!("{value}{unit}"), GREEN)
            .text_size(px(11.))
            .text_center()
            .w(px(86.))
            .flex_none()
            .h(px(20.))
            .bg(dialog_style::entry(BLACK))
            .truncate()
            .cursor_pointer();
        for button in [MouseButton::Left, MouseButton::Right] {
            clock = clock.on_mouse_down(
                button,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.open_nudge(e.position + point(px(-75.), px(10.)));
                    cx.notify();
                }),
            );
        }
        clock
    }
    pub(in super::super) fn nudge_target(&mut self, forward: bool, head_only: bool) {
        let Some(s) = self.state.as_ref() else { return };
        let n = i64::from(self.views.current.timing.nudge_samples(s.model.rate));
        let delta = if forward { n } else { -n };
        if !head_only && self.active_midi().is_some() && self.edit.range.is_none() {
            self.midi_action(midi_region::Command::Nudge(if forward { 1 } else { -1 }), 0);
            return;
        }
        if !head_only && self.region_address().is_some() {
            self.nudge_objects(delta);
            return;
        }
        let session = &s.snap.session;
        let at = (session.transport.sample + delta).clamp(0, session.end.max(0));
        self.send(Action::Seek(at));
    }
    fn jump_boundary(&mut self, next: bool, sync: bool) {
        let Some(s) = self.state.as_ref() else { return };
        let here = s.snap.session.transport.sample;
        let lanes = self.audio_lanes();
        let target = s
            .regions
            .iter()
            .filter(|r| lanes.is_empty() || lanes.contains(&r.track_id))
            .flat_map(|r| {
                if sync {
                    let mark = s.shapes.get(&r.id).and_then(|h| h.sync).unwrap_or(r.start);
                    [mark, mark]
                } else {
                    [r.start, r.start + r.length - 1]
                }
            })
            .filter(|&t| if next { t > here } else { t < here })
            .min_by_key(|t| t.abs_diff(here));
        if let Some(at) = target {
            self.send(Action::Seek(at))
        }
    }
    pub(super) fn nudge_key(&mut self, k: &Keystroke) -> bool {
        if self.views.current.lab_keys {
            return false;
        }
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let alt = k.modifiers.alt;
        let shift = k.modifiers.shift;
        let key = k.key.as_str();
        let forward = key == "right";
        match key {
            "n" | "т" if alt && !ctrl && !shift => self.open_nudge(point(px(525.), px(135.))),
            "add" | "subtract" | "kp_add" | "kp_subtract" if !alt && !ctrl => {
                self.nudge_target(key.ends_with("add"), false)
            }
            "left" | "right" if ctrl && alt && !shift => self.jump_boundary(forward, true),
            "left" | "right"
                if alt
                    && shift
                    && !ctrl
                    && self.state.as_ref().is_some_and(|s| s.film.is_none()) =>
            {
                self.jump_boundary(forward, false)
            }
            "left" | "right"
                if alt
                    && !ctrl
                    && !shift
                    && self.state.as_ref().is_some_and(|s| s.cues.is_none()) =>
            {
                self.nudge_target(forward, true)
            }
            "left" | "right" if !ctrl && !alt && !shift => self.nudge(forward),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Axis, Unit};
    #[test]
    fn exact_nudge_without_session_offset_or_unit_drift() {
        let a = Axis {
            rate: 48000,
            tc_rate: 48000,
            fps: 25.,
            offset: 96000,
            drop: false,
            beat: 24000.,
            meter: 4,
            denom: 4,
            simple: true,
        };
        assert_eq!(Unit::Timecode.text(240000, a), "00:00:05:00");
        assert_eq!(Unit::Timecode.read("00:00:05:00", a), Some(240000));
        assert_eq!(Unit::Timecode.read("00:00:00:25", a), None);
        assert_eq!(Unit::Milliseconds.read("2,125", a), Some(102));
        assert_eq!(Unit::Samples.read("0", a), None);
        assert_eq!(Unit::Samples.read("1.5", a), None);
        assert_eq!(Unit::Frames.read("2", a), Some(3840));
        let drop = Axis {
            drop: true,
            fps: 30000. / 1001.,
            ..a
        };
        assert_eq!(Unit::Timecode.read("00:01:00;00", drop), None);
        assert_eq!(Unit::Timecode.read("00:01:00;02", drop), Some(2882880));
        assert_eq!(Unit::Timecode.text(2882880, drop), "00:01:00;02");
    }
}
