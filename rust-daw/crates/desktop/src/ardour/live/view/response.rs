// SPDX-License-Identifier: GPL-3.0-or-later
//! Frequency analysis in the generic effect editor. See gtk2_ardour/plugin_eq_gui.cc
//! at Ardour 22ed8656c2533e325322ff11831448e5123e0d4b and tools/lab/engine/response.inc.h.
use super::*;
use serde::Deserialize;
use std::rc::Rc;
use std::time::Instant;

const RANGES: [i32; 6] = [6, 12, 15, 24, 36, 64];
const STEPS: [i32; 6] = [1, 3, 3, 5, 6, 12];
const MODES: [&str; 6] = ["off", "ratio", "input", "output", "input40", "output40"];
const LABELS: [&str; 6] = [
    "Выкл",
    "Выход / вход",
    "Вход",
    "Выход",
    "Вход +40 дБ",
    "Выход +40 дБ",
];
const XMAX: f32 = 1023.;

fn axis(freq: f32, rate: f32) -> f32 {
    let n = rate / 2000.;
    let k = n * (n - 2.);
    (k * 2. * freq / rate).ln_1p() / k.ln_1p()
}
fn hz(x: f32, rate: f32) -> f32 {
    let n = rate / 2000.;
    let k = n * (n - 2.);
    (k.ln_1p() * x).exp_m1() * rate / (2. * k)
}

#[derive(Deserialize)]
struct Packet {
    rate: u32,
    latency: u32,
    enabled: bool,
    impulse: Vec<[i32; 3]>,
    #[serde(default)]
    input: Vec<[i32; 2]>,
    #[serde(default)]
    output: Vec<[i32; 2]>,
}
impl Packet {
    fn valid(&self) -> bool {
        fn line<const N: usize>(points: &[[i32; N]]) -> bool {
            points.len() <= 1024
                && points.iter().all(|p| (0..=1023).contains(&p[0]))
                && points.windows(2).all(|p| p[1][0] > p[0][0])
        }
        (8000..=384000).contains(&self.rate)
            && self.impulse.len() >= 2
            && line(&self.impulse)
            && line(&self.input)
            && self.input.len() == self.output.len()
            && self
                .input
                .iter()
                .zip(&self.output)
                .all(|(a, b)| a[0] == b[0])
    }
}
#[derive(Default)]
pub(super) struct Probe {
    target: Option<(String, String)>,
    phase: bool,
    range: usize,
    mode: usize,
    data: Option<Rc<Packet>>,
    cursor: Option<f32>,
    paused: bool,
    failed: bool,
    subscribed: bool,
    waiting: bool,
    stamp: u64,
    seq: u64,
    streams: u64,
    last: Option<Instant>,
}

impl Probe {
    pub(super) fn matches(&self, route: &str, slot: &str) -> bool {
        self.target
            .as_ref()
            .is_some_and(|(r, p)| r == route && p == slot)
    }
    fn target(&mut self, to: Option<(String, String)>) {
        self.target = to;
        self.data = None;
        self.seq = 0;
        self.streams = 0;
        self.stamp += 1;
        self.last = None;
        self.failed = false;
        self.paused = false;
        self.cursor = None;
    }
    fn mode(&mut self, mode: usize) {
        if (self.mode == 0) != (mode == 0) {
            self.last = None;
            self.stamp += 1;
            self.streams = 0;
            self.data = None;
        }
        self.mode = mode;
    }
    pub(super) fn toggle(&mut self, route: &str, slot: &str) {
        if self.matches(route, slot) {
            self.target(None);
        } else {
            self.target(Some((route.into(), slot.into())));
            self.mode = 0;
            self.phase = true;
            self.range = 1;
        }
    }
    pub(super) fn status(&self) -> Value {
        match self.target.as_ref() {
            None => Value::Null,
            Some((r, p)) => {
                json!({"route":r,"slot":p,"phase":self.phase,"range_db":RANGES[self.range],
                "signal":MODES[self.mode],"frames":self.seq,"signals":self.streams,"paused":self.paused,
                "failed":self.failed,"ready":self.data.is_some()})
            }
        }
    }
    pub(super) fn frame(&self, a: &Value) -> Result<Value, String> {
        if !self.matches(
            a["route"].as_str().unwrap_or_default(),
            a["slot"].as_str().unwrap_or_default(),
        ) {
            return Err(crate::tr("Откройте частотный анализ этой вставки").into());
        }
        let mut r = self.status();
        if let Some(data) = &self.data {
            let at = |x: i32| (hz(x as f32 / XMAX, data.rate as f32) * 100.).round() / 100.;
            r["impulse"] = json!(
                data.impulse
                    .iter()
                    .map(|p| [at(p[0]), p[1] as f32 / 100., p[2] as f32 / 10.])
                    .collect::<Vec<_>>()
            );
            r["live"] = json!(
                data.input
                    .iter()
                    .zip(&data.output)
                    .map(|(i, o)| [at(i[0]), i[1] as f32 / 100., o[1] as f32 / 100.])
                    .collect::<Vec<_>>()
            );
            r["rate"] = json!(data.rate);
            r["latency"] = json!(data.latency);
            r["enabled"] = json!(data.enabled);
        }
        Ok(r)
    }
    fn sync(&mut self, paused: bool, tx: &SyncSender<Action>) {
        if paused && !self.paused {
            self.data = None;
            self.last = None;
            self.stamp += 1;
        }
        self.paused = paused;
        if self.waiting {
            return;
        }
        let plan = if let Some((r, p)) = self.target.as_ref().filter(|_| !paused && !self.failed) {
            if self
                .last
                .is_some_and(|start| start.elapsed() < Duration::from_millis(250))
            {
                return;
            }
            json!({"route":r,"slot":p,"signal":self.mode!=0})
        } else if self.subscribed {
            Value::Null
        } else {
            return;
        };
        let active = !plan.is_null();
        if tx.try_send(Action::Response(self.stamp, plan)).is_ok() {
            self.subscribed = active;
            self.waiting = true;
            self.last = active.then(Instant::now);
        }
    }
    pub(super) fn receive(&mut self, stamp: u64, reply: Value) -> bool {
        self.waiting = false;
        if stamp != self.stamp || !self.subscribed {
            return false;
        }
        if reply["paused"] == true {
            self.data = None;
            self.paused = true;
        } else if let Ok(mut frame) = serde_json::from_value::<Packet>(reply)
            && frame.valid()
        {
            self.seq += 1;
            if !frame.input.is_empty() {
                self.streams += 1;
            } else if frame.enabled
                && self.mode != 0
                && let Some(old) = self.data.take()
                && old.rate == frame.rate
                && old.latency == frame.latency
                && old.enabled
            {
                frame.input = old.input.clone();
                frame.output = old.output.clone();
            }
            self.data = Some(Rc::new(frame));
        } else {
            self.data = None;
            self.failed = true;
        }
        true
    }
}
impl Live {
    pub(super) fn configure_response(&mut self, a: &Value) -> Result<(), String> {
        let route = a["route"].as_str().ok_or(crate::tr("Канал"))?;
        let slot = a["slot"].as_str().ok_or(crate::tr("Вставка"))?;
        if a["visible"] == false {
            if !self.probe.matches(route, slot) {
                return Err(crate::tr("Нет анализа этой вставки").into());
            }
            self.probe.target(None);
            return Ok(());
        }
        let mode = MODES
            .iter()
            .position(|m| a["signal"] == *m)
            .ok_or(crate::tr("Живой сигнал"))?;
        let range = RANGES
            .iter()
            .position(|r| a["range_db"] == *r)
            .ok_or(crate::tr("Диапазон"))?;
        let phase = a["phase"].as_bool().ok_or(crate::tr("Фаза"))?;
        let ok = self.state.as_ref().is_some_and(|s| {
            s.music.console.iter().any(|r| {
                r.id == route
                    && r.slots
                        .iter()
                        .any(|p| p.id == slot && p.kind == "fx" && !p.uri.is_empty())
            })
        });
        if !ok {
            return Err(crate::tr("Нужна аудиовставка канала").into());
        }
        if !self.panel_visible(route, slot) {
            self.open_panel(route, slot, "")?;
        }
        if !self.probe.matches(route, slot) || self.probe.failed {
            self.probe.target(Some((route.into(), slot.into())));
        }
        self.probe.phase = phase;
        self.probe.range = range;
        self.probe.mode(mode);
        Ok(())
    }
    pub(super) fn sync_response(&mut self) {
        if let Some((r, p)) = &self.probe.target
            && (self.failed || self.closing || !self.panel_visible(r, p))
        {
            self.probe.target(None);
        }
        let paused = self.offline
            || self
                .state
                .as_ref()
                .is_none_or(|s| s.punch.is_some() || s.snap.session.transport.exporting());
        self.probe.sync(paused, &self.tx);
    }
}
fn live(mode: usize, dry: f32, wet: f32) -> f32 {
    match mode {
        1 => wet - dry,
        2 => dry,
        3 => wet,
        4 => dry + 40.,
        5 => wet + 40.,
        _ => 0.,
    }
}
const YELLOW: u32 = 0xd4d465;
const CYAN: u32 = 0x44cce4;
impl Packet {
    fn plot(&self, b: Bounds<Pixels>, w: &mut Window, range: f32, phase: bool, mode: usize) {
        let line = |series: &mut dyn Iterator<Item = (i32, f32)>,
                    color: u32,
                    width: f32,
                    w: &mut Window| {
            let mut curve = PathBuilder::stroke(px(width));
            let mut first = true;
            for (x, y) in series {
                let p = b.origin
                    + point(
                        b.size.width * (x as f32 / XMAX),
                        b.size.height * ((1. - y) * 0.5).clamp(0., 1.),
                    );
                if first {
                    curve.move_to(p);
                    first = false;
                } else {
                    curve.line_to(p);
                }
            }
            if !first && let Ok(path) = curve.build() {
                w.paint_path(path, rgb(color));
            }
        };
        if mode != 0 {
            line(
                &mut self.input.iter().zip(&self.output).map(|(i, o)| {
                    (
                        i[0],
                        live(mode, i[1] as f32 / 100., o[1] as f32 / 100.) / range,
                    )
                }),
                0x24ee59,
                1.,
                w,
            );
        }
        if phase {
            line(
                &mut self.impulse.iter().map(|p| (p[0], p[2] as f32 / 3600.)),
                0xf24d33,
                0.95,
                w,
            );
        }
        line(
            &mut self
                .impulse
                .iter()
                .map(|p| (p[0], p[1] as f32 / (range * 100.))),
            0xf1f1f1,
            1.35,
            w,
        );
    }
    fn info(&self, cursor: Option<f32>, mode: usize) -> String {
        if let Some(x) = cursor {
            let at = (x * XMAX).round() as i32;
            let nearest = |n: i32| (n - at).abs();
            let p = self.impulse.iter().min_by_key(|p| nearest(p[0])).unwrap();
            let mut info = crate::i18n::message(
                "{:.1} Гц    {:+.2} дБ    {:+.1}°",
                &[
                    format_args!("{:.1}", hz(p[0] as f32 / XMAX, self.rate as f32)),
                    format_args!("{:+.2}", p[1] as f32 / 100.),
                    format_args!("{:+.1}", p[2] as f32 / 10.),
                ],
            );
            if mode != 0
                && let Some((i, o)) = self
                    .input
                    .iter()
                    .zip(&self.output)
                    .min_by_key(|(i, _)| nearest(i[0]))
            {
                info.push_str(&crate::i18n::message(
                    "     {}   {:+.1} дБ",
                    &[
                        format_args!("{}", crate::tr(LABELS[mode])),
                        format_args!("{:+.1}", live(mode, i[1] as f32 / 100., o[1] as f32 / 100.)),
                    ],
                ));
            }
            info
        } else if !self.enabled {
            crate::tr("Обход   ·   виден отклик отдельной копии эффекта").to_owned()
        } else if mode != 0 && self.input.is_empty() {
            crate::tr("Импульс   ·   ожидание сигнала").into()
        } else {
            crate::i18n::message(
                "Импульс   ·   {} Гц   ·   задержка {} отсч.",
                &[
                    format_args!("{}", self.rate),
                    format_args!("{}", self.latency),
                ],
            )
        }
    }
}

impl Probe {
    pub(super) fn draw(&self, cx: &Context<Live>, origin: f32, width: f32, height: f32) -> Div {
        let data = self.data.clone();
        let phase = self.phase;
        let mode = self.mode;
        let range = RANGES[self.range];
        let rate = data.as_ref().map_or(48000., |p| p.rate as f32);
        let info = if self.failed {
            crate::tr("Измерение недоступно").into()
        } else if self.paused {
            crate::tr("Измерение приостановлено").into()
        } else {
            data.as_ref().map_or_else(
                || crate::tr("Измерение…").to_owned(),
                |p| p.info(self.cursor, mode),
            )
        };
        let mut graph = div()
            .flex_1()
            .min_h_0()
            .relative()
            .bg(rgb(0x040505))
            .overflow_hidden()
            .id("probe-graph")
            .on_hover(cx.listener(|v, inside: &bool, _, cx| {
                if !inside && v.probe.cursor.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                if !e.dragging() {
                    v.probe.cursor = Some(
                        ((f32::from(e.position.x) - origin - 1.) / (width - 2.)).clamp(0., 1.),
                    );
                    cx.notify();
                }
            }));
        for freq in [30, 60, 125, 250, 500, 1000, 2000, 5000, 10000, 15000, 20000] {
            if freq as f32 >= rate * 0.5 || (width < 520. && matches!(freq, 30 | 15000)) {
                continue;
            }
            let x = relative(axis(freq as f32, rate));
            let tag = if freq < 1000 {
                freq.to_string()
            } else {
                crate::i18n::message("{}к", &[format_args!("{}", freq / 1000)])
            };
            graph = graph
                .child(
                    div()
                        .absolute()
                        .left(x)
                        .h_full()
                        .w(px(0.7))
                        .bg(rgb(0x303131)),
                )
                .child(
                    label(tag, 0x939797)
                        .absolute()
                        .top(px(1.))
                        .left(x)
                        .ml(px(-11.))
                        .w(px(22.))
                        .text_center()
                        .text_size(px(10.)),
                );
        }
        let step = STEPS[self.range] * (if height < 192. { 2 } else { 1 });
        let mut db = 0;
        while db < range {
            for gain in [db, -db] {
                let y = relative(0.5 - gain as f32 / (2. * range as f32));
                graph = graph
                    .child(
                        div()
                            .absolute()
                            .top(y)
                            .h(px(0.7))
                            .w_full()
                            .bg(rgb(if db == 0 { 0x666969 } else { 0x27282a })),
                    )
                    .child(
                        label(format!("{gain:+}"), 0xb3b6b5)
                            .absolute()
                            .top(y)
                            .mt(px(-7.))
                            .left(px(2.))
                            .text_size(px(10.)),
                    );
                if db == 0 {
                    break;
                }
            }
            db += step;
        }
        if phase {
            for deg in [-180, -135, -90, -45, 45, 90, 135, 180] {
                if height < 260. && deg % 90 != 0 {
                    continue;
                }
                let y = relative(0.5 - deg as f32 / 720.);
                graph = graph
                    .child(
                        div()
                            .absolute()
                            .top(y)
                            .h(px(0.6))
                            .w_full()
                            .bg(rgb(0x42421e)),
                    )
                    .child(
                        label(format!("{deg}°"), YELLOW)
                            .absolute()
                            .top(y)
                            .mt(px(-7.))
                            .right(px(2.))
                            .text_size(px(10.)),
                    );
            }
        }
        if let Some(x) = self.cursor {
            graph = graph.child(
                div()
                    .absolute()
                    .left(relative(x))
                    .w(px(0.8))
                    .h_full()
                    .bg(rgb(0x9ca0a0)),
            );
        }
        if let Some(p) = data {
            graph = graph.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| p.plot(b, w, range as f32, phase, mode),
                )
                .size_full(),
            );
        }
        stack()
            .flex_none()
            .h(px(height))
            .child(
                pack()
                    .px_1()
                    .h(px(19.))
                    .flex_none()
                    .child(
                        label(crate::tr("Частотный анализ"), INK)
                            .text_size(px(11.))
                            .flex_none(),
                    )
                    .child(
                        label(info, if self.failed { GOLD } else { MUTED })
                            .truncate()
                            .ml_1()
                            .text_size(px(11.)),
                    ),
            )
            .child(graph)
            .child(
                pack()
                    .h(px(26.))
                    .px_1()
                    .flex_none()
                    .when(width >= 445., |b| {
                        b.child(label(crate::tr("Диапазон"), MUTED).text_size(px(11.)))
                    })
                    .child(
                        tool(
                            cx,
                            "probe-rng",
                            crate::i18n::message("±{range} дБ  ▸", &[format_args!("{range}")]),
                            false,
                            |v, _, _| {
                                v.probe.range = (v.probe.range + 1) % RANGES.len();
                            },
                        )
                        .w(px(70.)),
                    )
                    .when(width >= 445., |b| {
                        b.child(
                            label(crate::tr("Живой сигнал"), CYAN)
                                .ml_1()
                                .text_size(px(11.)),
                        )
                    })
                    .child(
                        tool(
                            cx,
                            "probe-mode",
                            format!("{}  ▸", crate::tr(LABELS[mode])),
                            mode != 0,
                            |v, _, _| {
                                v.probe.mode((v.probe.mode + 1) % MODES.len());
                            },
                        )
                        .w(px(109.)),
                    )
                    .child(tool(
                        cx,
                        "probe-phase",
                        if width > 505. {
                            crate::tr("Показывать фазу")
                        } else {
                            crate::tr("Фаза")
                        },
                        phase,
                        |v, _, _| {
                            v.probe.phase = !v.probe.phase;
                        },
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, MODES, Packet, Probe, Value, axis, hz, json, live};
    #[test]
    fn ardour_axis_center_inverse_and_live_modes() {
        for rate in [32000., 44100., 48000., 96000., 192000.] {
            assert!((axis(1000., rate) - 0.5).abs() < 0.00001);
            for f in [0., 20., 30., 100., 1000., 15000., rate / 2.] {
                assert!((hz(axis(f, rate), rate) - f).abs() < 0.1);
            }
        }
        let modes: Vec<_> = (0..MODES.len()).map(|m| live(m, -47., -53.)).collect();
        assert_eq!(modes, [0., -6., -47., -53., -7., -13.]);
    }

    fn flat() -> Value {
        json!({"enabled":true,"rate":48000,"latency":240,"impulse":[[0,0,0],[512,-605,450],[1023,18,-200]],
               "input":[[64,-3050]],"output":[[64,-3650]]})
    }

    #[test]
    fn pending_frames_do_not_follow_another_insert_or_recording() {
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let mut p = Probe::default();
        p.toggle("r", "one");
        p.sync(false, &tx);
        let old = p.stamp;
        p.toggle("r", "two");
        assert!(!p.receive(old, flat()));
        assert!(p.data.is_none());
        let Action::Response(_, a) = rx.recv().unwrap() else {
            panic!()
        };
        assert_eq!(a["slot"], "one");
        p.mode(1);
        p.sync(false, &tx);
        assert!(p.receive(p.stamp, flat()));
        assert!(p.frame(&json!({"route":"r","slot":"one"})).is_err());
        let target = json!({"route":"r","slot":"two"});
        let f = p.frame(&target).unwrap();
        assert_eq!(f["impulse"][1][2], 45.);
        assert_eq!(f["live"][0][1], -30.5);
        assert_eq!(f["live"][0][2], -36.5);
        p.sync(true, &tx);
        assert!(p.frame(&target).unwrap()["live"].is_null());
        let _ = rx.recv().unwrap();
        assert!(matches!(
            rx.recv().unwrap(),
            Action::Response(_, Value::Null)
        ));
    }
    #[test]
    fn reject_skewed_or_unsorted_spectra() {
        for invalid in [
            json!({"input":[[3,-200]]}),
            json!({"output":[]}),
            json!({"rate":0}),
            json!({"impulse":[[0,0,0],[0,0,0]]}),
            json!({"impulse":[[99,0,0],[44,0,0]]}),
            json!({"impulse":[[0,0,0],[1024,0,0]]}),
        ] {
            let mut x = flat();
            x.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(!serde_json::from_value::<Packet>(x).unwrap().valid());
        }
    }
}
