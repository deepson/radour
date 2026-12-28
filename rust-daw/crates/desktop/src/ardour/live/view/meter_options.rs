// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-01, UX-02. Profile for metering in all three views.
//! Reference options, calibration and peak hold:
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/rc_option_editor.cc#L4919-L5063
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/widgets/fastmeter.cc#L705-L733
//! The GTK timer ticks every 40ms. Use monotonic time instead of frames.
use super::*;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Peak,
    Peak0,
    Rms,
    Din,
    Nordic,
    Bbc,
    Ebu,
    K20,
    K14,
    K12,
    Vu,
}
impl Kind {
    fn tag(self) -> &'static str {
        meters::NAMES[self as usize].0
    }
}
const KINDS: [Kind; 11] = [
    Kind::Peak,
    Kind::Peak0,
    Kind::Rms,
    Kind::Din,
    Kind::Nordic,
    Kind::Bbc,
    Kind::Ebu,
    Kind::K20,
    Kind::K14,
    Kind::K12,
    Kind::Vu,
];
const HOLD: [u16; 4] = [0, 1600, 4000, 8000];
const FALL: [u16; 7] = [0, 66, 86, 120, 133, 200, 320];
pub(super) const LINE: [i8; 4] = [-24, -20, -18, -15];
pub(super) const VU: [i8; 4] = [-2, 0, 4, 8];
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    pub hold_ms: u16,
    falloff_tenths: u16,
    pub lineup: i8,
    pub din: i8,
    pub vu: i8,
    pub threshold_tenths: i8,
    master: Kind,
    track: Kind,
    bus: Kind,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            hold_ms: 4000,
            falloff_tenths: 133,
            lineup: -18,
            din: -15,
            vu: 4,
            threshold_tenths: 0,
            master: Kind::K14,
            track: Kind::Peak,
            bus: Kind::Peak,
        }
    }
}
impl Settings {
    pub fn valid(self) -> bool {
        HOLD.contains(&self.hold_ms)
            && FALL.contains(&self.falloff_tenths)
            && LINE.contains(&self.lineup)
            && LINE.contains(&self.din)
            && VU.contains(&self.vu)
            && (-100..=0).contains(&self.threshold_tenths)
    }
    fn native(self) -> (u16, Kind, Kind) {
        (self.falloff_tenths, self.track, self.bus)
    }
    pub fn alarm(self, reading: Option<f32>) -> bool {
        reading.is_some_and(|db| db >= self.threshold_tenths as f32 / 10.)
    }
}
#[derive(Default)]
pub(super) struct Watch {
    requested: Option<(u16, Kind, Kind)>,
    pub pending: bool,
    pub failed: bool,
    pub picker: Option<(usize, usize)>,
}
impl Live {
    pub(super) fn sync_meter_options(&mut self) {
        if self.offline || self.state.is_none() || self.closing || self.failed {
            self.meter_watch = Default::default();
            self.meter_history = Default::default();
            return;
        }
        let watch = &mut self.meter_watch;
        let config = self.views.current.metering.native();
        if !watch.pending
            && watch.requested != Some(config)
            && self
                .tx
                .try_send(Action::MeterOptions(json!(config)))
                .is_ok()
        {
            watch.requested = Some(config);
            watch.pending = true;
            watch.failed = false;
        }
    }
    pub(super) fn meter_pref_status(&self) -> Value {
        let watch = &self.meter_watch;
        let mut status = json!(self.views.current.metering);
        status["pending"] =
            json!(watch.pending || watch.requested != Some(self.views.current.metering.native()));
        status["error"] = json!(watch.failed);
        status
    }
    pub(super) fn set_meter_options(&mut self, args: Value) -> Result<(), String> {
        let options: Settings = serde_json::from_value(args)
            .map_err(|_| crate::tr("Неверные параметры индикаторов"))?;
        if !options.valid() {
            return Err(crate::tr("Проверьте параметры индикаторов").into());
        }
        self.change(|p| p.metering = options);
        self.meter_watch.picker = None;
        Ok(())
    }
}
pub(in super::super) fn master_for_new() -> &'static str {
    Layout::load()
        .ok()
        .flatten()
        .map_or(Kind::K14, |v| v.metering.master)
        .tag()
}

const OPTIONS: [&str; 9] = [
    "Удержание пика",
    "Скорость спадания",
    "Точка выравнивания, 0 dBu",
    "Выравнивание IEC1/DIN",
    "Стандарт VU",
    "Порог индикатора, dBFS",
    "Мастер новой сессии",
    "Новые шины",
    "Новые дорожки",
];
fn entries(i: usize) -> &'static [&'static str] {
    match i {
        0 => &[
            "Выкл.",
            "Короткое · 1,6 с",
            "Среднее · 4 с",
            "Длинное · 8 с",
        ],
        1 => &[
            "Выкл. · до сброса",
            "6,6 дБ/с",
            "8,6 дБ/с · BBC, EBU PPM",
            "12 дБ/с · DIN",
            "13,3 дБ/с · EBU Digi PPM",
            "20 дБ/с",
            "32 дБ/с",
        ],
        2 | 3 => &[
            "−24 dBFS · SMPTE US",
            "−20 dBFS · SMPTE",
            "−18 dBFS · EBU, BBC",
            "−15 dBFS · DIN",
        ],
        4 => &[
            "0 VU = −2 dBu",
            "0 VU = 0 dBu",
            "0 VU = +4 dBu",
            "0 VU = +8 dBu",
        ],
        _ => &[],
    }
}
fn choices(i: usize) -> usize {
    if i >= 6 {
        KINDS.len()
    } else {
        entries(i).len()
    }
}
fn name(i: usize, n: usize) -> &'static str {
    if i >= 6 {
        crate::tr(meters::NAMES[n].1)
    } else {
        crate::tr(entries(i)[n])
    }
}
fn index<T: Copy + PartialEq>(values: &[T], value: T) -> usize {
    values.iter().position(|v| *v == value).unwrap_or_default()
}
impl Settings {
    fn choice(self, i: usize) -> usize {
        match i {
            0 => index(&HOLD, self.hold_ms),
            1 => index(&FALL, self.falloff_tenths),
            2 => index(&LINE, self.lineup),
            3 => index(&LINE, self.din),
            4 => index(&VU, self.vu),
            6 => self.master as usize,
            7 => self.bus as usize,
            8 => self.track as usize,
            _ => 0,
        }
    }
    fn select(&mut self, i: usize, n: usize) {
        match i {
            0 => self.hold_ms = HOLD[n],
            1 => self.falloff_tenths = FALL[n],
            2 => self.lineup = LINE[n],
            3 => self.din = LINE[n],
            4 => self.vu = VU[n],
            6 => self.master = KINDS[n],
            7 => self.bus = KINDS[n],
            8 => self.track = KINDS[n],
            _ => {}
        }
    }
}
impl Live {
    pub(super) fn meter_pref_panel(
        &self,
        cx: &Context<Self>,
        mut body: Stateful<Div>,
    ) -> Stateful<Div> {
        let settings = self.views.current.metering;
        for (i, title) in OPTIONS.iter().enumerate() {
            if i == 6 {
                body = body.child(
                    label(crate::tr("Индикаторы по умолчанию"), GOLD)
                        .mt_2()
                        .flex_none(),
                );
            }
            let mut line = pack()
                .w_full()
                .h(px(26.))
                .flex_none()
                .child(label(crate::tr(title), INK).flex_1().min_w_0().truncate());
            if i == 5 {
                for (n, (delta, glyph)) in
                    [(-10, "−1"), (-1, "−0,1"), (0, ""), (1, "+0,1"), (10, "+1")]
                        .into_iter()
                        .enumerate()
                {
                    if delta == 0 {
                        line = line.child(
                            field(
                                format!("{:.1}", settings.threshold_tenths as f32 / 10.)
                                    .replace('.', ","),
                            )
                            .w(px(53.))
                            .justify_center(),
                        );
                    } else {
                        line = line.child(
                            tool(cx, ("meter-deci", n), glyph, false, move |v, _, _| {
                                v.change(|p| {
                                    p.metering.threshold_tenths =
                                        (p.metering.threshold_tenths + delta).clamp(-100, 0)
                                })
                            })
                            .w(px(39.)),
                        );
                    }
                }
            } else {
                let selected = settings.choice(i);
                line = line.child(
                    tool(
                        cx,
                        ("meter-option", i),
                        format!("{}   ▾", name(i, selected)),
                        false,
                        move |v, _, _| {
                            v.meter_watch.picker = Some((i, selected));
                        },
                    )
                    .w(px(216.))
                    .text_size(px(11.5)),
                );
            }
            body = body.child(line);
        }
        let status = if self.meter_watch.failed {
            crate::tr("Ошибка применения")
        } else if self.meter_watch.pending {
            crate::tr("Применяю…")
        } else {
            crate::tr("Параметры профиля")
        };
        body.child(
            pack()
                .mt_1()
                .flex_none()
                .child(
                    label(status, if self.meter_watch.failed { RED } else { MUTED })
                        .truncate()
                        .flex_1(),
                )
                .child(tool(
                    cx,
                    "meter-factory",
                    crate::tr("Сбросить замер"),
                    false,
                    |v, _, _| v.change(|p| p.metering = Settings::default()),
                )),
        )
    }
    pub(super) fn meter_dropdown(&self, cx: &Context<Self>) -> Div {
        let Some((i, hover)) = self.meter_watch.picker else {
            return div();
        };
        let now = self.views.current.metering.choice(i);
        let mut menu = stack()
            .p_1()
            .w(px(248.))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .child(label(crate::tr(OPTIONS[i]), GOLD).px_1().h(px(22.)));
        for n in 0..choices(i) {
            menu = menu.child(
                label(
                    format!("{}   {}", if now == n { "✓" } else { "   " }, name(i, n)),
                    INK,
                )
                .w_full()
                .h(px(20.))
                .line_height(px(20.))
                .px_1()
                .cursor_pointer()
                .when(n == hover, |b| b.bg(dialog_style::selected(0x505b69)))
                .hover(|b| b.bg(dialog_style::hover(0x596a76)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.change(|p| p.metering.select(i, n));
                        v.meter_watch.picker = None;
                        cx.notify();
                    }),
                ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.meter_watch.picker = None;
                    cx.notify();
                }),
            )
            .child(menu)
    }
    pub(super) fn meter_pref_key(&mut self, key: &Keystroke) -> bool {
        let Some((i, n)) = self.meter_watch.picker else {
            return false;
        };
        let count = choices(i);
        let pick = &mut self.meter_watch.picker;
        match key.key.as_str() {
            "up" => *pick = Some((i, (n + count - 1) % count)),
            "down" => *pick = Some((i, (n + 1) % count)),
            "home" => *pick = Some((i, 0)),
            "end" => *pick = Some((i, count - 1)),
            "enter" | "space" => {
                *pick = None;
                self.change(|p| p.metering.select(i, n));
            }
            "escape" => *pick = None,
            _ => (),
        }
        true
    }
}
