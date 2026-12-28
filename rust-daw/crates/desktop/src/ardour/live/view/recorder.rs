// SPDX-License-Identifier: GPL-3.0-or-later
// REC-01/03. Recorder layout and input actions follow gtk2_ardour/recorder_ui.cc
// (C) 2020 Robin Gareus, Ardour 22ed8656c2533e325322ff11831448e5123e0d4b.
use super::*;

#[derive(Default)]
pub(super) struct Inputs {
    active: bool,
    waiting: bool,
    reset: bool,
    last: Option<Instant>,
    frame: u64,
    samples: Option<u64>,
    meters: HashMap<String, Meter>,
    spill: Option<String>,
    narrow: bool,
    journal: bool,
}
#[derive(Default)]
struct Meter {
    level: Option<f64>,
    peak: Option<f64>,
    mask: u32,
    history: std::collections::VecDeque<(Instant, Option<f64>)>,
}
fn db(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && *v > 1e-8)
        .map(|v| v.log10() * 20.)
}
fn routes(s: &State) -> impl Iterator<Item = &Strip> {
    s.music
        .console
        .iter()
        .filter(|r| !r.master && !r.bus && !r.hidden)
}
fn matches_port(r: &Strip, port: &str) -> bool {
    r.external_in
        .iter()
        .chain(&r.midi_external_in)
        .any(|(_, p)| p == port)
}
fn patches(s: &State, port: &str) -> usize {
    routes(s).filter(|r| matches_port(r, port)).count()
}
impl Inputs {
    pub(super) fn sync(&mut self, active: bool, tx: &SyncSender<Action>) {
        if !active {
            self.last = None;
            self.spill = None;
            self.reset = false;
            self.meters.clear();
            if self.active && !self.waiting && tx.try_send(Action::InputLevels(None)).is_ok() {
                self.active = false;
                self.waiting = true;
            }
        } else if !self.waiting
            && (self.reset
                || self
                    .last
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(55)))
            && tx.try_send(Action::InputLevels(Some(self.reset))).is_ok()
        {
            self.active = true;
            self.waiting = true;
            self.last = Some(Instant::now());
            self.reset = false;
        }
    }
    pub(super) fn receive(&mut self, reply: Value) -> bool {
        self.waiting = false;
        let Some(rows) = reply["levels"].as_array() else {
            return false;
        };
        if !self.active || self.reset {
            return false;
        }
        self.samples = reply["samples"].as_u64();
        let mut current = HashMap::with_capacity(rows.len());
        let now = Instant::now();
        for r in rows {
            let Some(name) = r[0].as_str() else { continue };
            let mut m = self.meters.remove(name).unwrap_or_default();
            if r.get(2).is_some() {
                m.level = db(&r[1]);
                m.peak = db(&r[2]);
                while m
                    .history
                    .front()
                    .is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(5))
                {
                    m.history.pop_front();
                }
                m.history.push_back((now, m.level));
            } else {
                m.mask = r[1].as_u64().unwrap_or_default() as u32;
            }
            current.insert(name.to_string(), m);
        }
        self.meters = current;
        self.frame = self.frame.wrapping_add(1);
        true
    }
    pub(super) fn reset(&mut self, page: Page) -> Result<(), String> {
        if page != Page::Recorder {
            return Err(crate::tr("Откройте рекордер клавишей F9").into());
        }
        self.reset = true;
        Ok(())
    }
    pub(super) fn configure(&mut self, s: &State, page: Page, a: &Value) -> Result<(), String> {
        if page != Page::Recorder {
            return Err(crate::tr("Откройте рекордер клавишей F9").into());
        }
        let n = a["index"].as_u64().ok_or(crate::tr("Индекс входа"))? as usize;
        let compact = a["compact"]
            .as_bool()
            .ok_or(crate::tr("Компактный режим"))?;
        self.spill = match a["filter"].as_str() {
            Some("all") if n == 0 => None,
            Some("audio") => Some(
                s.ports
                    .inputs
                    .get(n)
                    .ok_or(crate::tr("Нет такого аудиовхода"))?
                    .clone(),
            ),
            Some("midi") => Some(
                s.ports
                    .midi_inputs
                    .get(n)
                    .ok_or(crate::tr("Нет такого MIDI-входа"))?
                    .clone(),
            ),
            _ => return Err(crate::tr("Проверьте фильтр входов").into()),
        };
        self.narrow = compact;
        self.journal = a["journal"].as_bool().unwrap_or(false);
        Ok(())
    }
    fn remaining(&self, s: &State, target: &[String]) -> Option<u64> {
        let n = if target.is_empty() {
            1
        } else {
            s.music
                .console
                .iter()
                .filter(|r| !r.midi_track && target.contains(&r.id))
                .map(|r| u64::from(r.inputs))
                .sum::<u64>()
        };
        if n == 0 {
            return None;
        }
        let written = s.punch.map_or(0, |start| {
            (s.snap.session.transport.sample - start).max(0) as u64
        });
        Some((self.samples? / n).saturating_sub(written) / u64::from(s.snap.session.rate.max(1)))
    }
    pub(super) fn frame(&self, s: &State, page: Page, target: &[String]) -> Result<Value, String> {
        if page != Page::Recorder {
            return Err(crate::tr("Откройте рекордер клавишей F9").into());
        }
        let ports = |names: &[String], midi: bool| {
            names.iter().enumerate().map(|(i,name)|{
            let meter=self.meters.get(name);
            let mut row=json!({"index":i,"ready":meter.is_some(),"tracks":patches(s,name),"filter":self.spill.as_ref()==Some(name)});
            if midi{row["activity"]=json!(meter.map(|m|m.mask))}
            else{row["db"]=json!(meter.and_then(|m|m.level));row["peak_db"]=json!(meter.and_then(|m|m.peak))}
            row
        }).collect::<Vec<_>>()
        };
        Ok(
            json!({"frame":self.frame,"remaining_seconds":self.remaining(s,target),"compact":self.narrow,"journal":self.journal,"audio":ports(&s.ports.inputs,false),"midi":ports(&s.ports.midi_inputs,true),
            "tracks":self.visible_routes(s).map(|(_,r)|&r.id).collect::<Vec<_>>() }),
        )
    }
    fn visible_routes<'a>(&'a self, s: &'a State) -> impl Iterator<Item = (usize, &'a Strip)> {
        let active = self
            .spill
            .as_ref()
            .filter(|p| s.ports.inputs.contains(p) || s.ports.midi_inputs.contains(p));
        routes(s)
            .enumerate()
            .filter(move |(_, r)| active.is_none_or(|name| matches_port(r, name)))
    }
}

const H: f32 = 21.;
const HEADERS: f32 = 396.;
fn fraction(db: Option<f64>) -> f32 {
    db.map_or(0., |v| ((v as f32 + 60.) / 60.).clamp(0., 1.))
}
fn fill_bar(level: Option<f64>, peak: Option<f64>) -> Div {
    let f = fraction(level);
    let pk = fraction(peak);
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(rgb(0x282828))
        .overflow_hidden()
        .child(div().h_full().w(relative(f)).bg(rgb(if f >= 1. {
            0xe94f36
        } else if f > 0.9 {
            0xe2c551
        } else {
            0x689e58
        })))
        .when(pk > 0., |p| {
            p.child(
                div()
                    .absolute()
                    .left(relative(pk.min(0.99)))
                    .top_0()
                    .h_full()
                    .w(px(1.5))
                    .bg(rgb(if pk >= 1. { RED } else { INK })),
            )
        })
}
fn input_plot(meter: Option<&Meter>, midi: bool, compact: bool) -> Div {
    let mut chart = stack()
        .min_w_0()
        .flex_1()
        .h_full()
        .gap(px(1.))
        .bg(rgb(BLACK));
    if midi {
        let mask = meter.map_or(0, |m| m.mask);
        let mut keys = row().size_full().gap(px(1.));
        for n in 0..17 {
            keys = keys.child(div().h_full().flex_1().bg(rgb(if mask & (1 << n) != 0 {
                GREEN
            } else {
                0x323232
            })));
        }
        chart.child(keys)
    } else {
        chart = chart.child(
            div()
                .flex()
                .h(px(if compact { 12. } else { 8. }))
                .child(fill_bar(
                    meter.and_then(|m| m.level),
                    meter.and_then(|m| m.peak),
                )),
        );
        if compact {
            return chart;
        }
        let now = Instant::now();
        let data = meter
            .map(|m| {
                m.history
                    .iter()
                    .map(|(t, l)| {
                        (
                            (1. - now.duration_since(*t).as_secs_f32() / 5.).clamp(0., 1.),
                            fraction(*l),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        chart.child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let h = f32::from(b.size.height);
                    let width = f32::from(b.size.width);
                    for (p, value) in data {
                        let x = (width * p).round();
                        let h1 = (h * value).round();
                        if h1 >= 1. {
                            w.paint_quad(fill(
                                Bounds::new(
                                    b.origin + point(px(x), px(h - h1)),
                                    size(px((width * 0.011).max(1.)), px(h1)),
                                ),
                                rgb(if value >= 1. { RED } else { 0x91b3c9 }),
                            ))
                        }
                    }
                },
            )
            .flex_1()
            .w_full(),
        )
    }
}
fn number(db: Option<f64>) -> String {
    db.map_or_else(|| "−∞".into(), |d| format!("{d:+.1}"))
}

impl Live {
    fn recorder_port(
        &self,
        cx: &Context<Self>,
        s: &State,
        port: &str,
        index: usize,
        midi: bool,
    ) -> Div {
        let active = self.recorder.spill.as_deref() == Some(port);
        let meter = self.recorder.meters.get(port);
        let n = patches(s, port);
        let compact = self.recorder.narrow;
        let name = port.to_owned();
        let id = format!("rec-{}-{index}", if midi { "m" } else { "a" });
        let mut detail = pack()
            .min_w_0()
            .flex_1()
            .h(px(if compact { 18. } else { 30. }))
            .child(
                tool(
                    cx,
                    SharedString::from(format!("{id}-spill")),
                    if n > 0 {
                        format!("({n})")
                    } else {
                        "—".into()
                    },
                    active,
                    move |v, _, _| {
                        v.recorder.spill = if active { None } else { Some(name.clone()) }
                    },
                )
                .h_full()
                .w(px(34.))
                .px_0()
                .flex_none(),
            );
        let addr = port.to_owned();
        let select = !midi && self.input.as_deref() == Some(port);
        let title = if compact {
            format!(
                "{} {}",
                if midi { "MIDI" } else { crate::tr("Вх.") },
                index + 1
            )
        } else {
            port.split_once(':')
                .map_or(port.to_owned(), |(device, ch)| {
                    format!("{device} · {}", mixer::audio_port_name(ch))
                })
        };
        let mut button = field(title)
            .h_full()
            .w(px(if compact { 52. } else { 146. }))
            .px_1()
            .truncate()
            .when(select, |d| d.border_color(rgb(GREEN)));
        if !midi {
            button = button
                .cursor_pointer()
                .hover(|b| b.bg(rgb(0x515e69)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        if !v.arming && v.state.as_ref().is_some_and(|s| s.punch.is_none()) {
                            v.input = Some(addr.clone());
                            v.status = crate::i18n::message(
                                "Монофонический вход записи · {addr}",
                                &[format_args!("{addr}")],
                            );
                        }
                        cx.notify()
                    }),
                );
        }
        detail = detail.child(button);
        let link = port.to_owned();
        if let Some(r) = routes(s).find(|r| {
            r.id == self.selected
                && r.midi_track == midi
                && if midi {
                    r.midi_inputs == 1
                } else {
                    r.inputs == 1
                }
        }) {
            let on = matches_port(r, port);
            let name = r.name.clone();
            let id = r.id.clone();
            let occupied = !on
                && (if midi {
                    !r.midi_external_in.is_empty()
                } else {
                    !r.external_in.is_empty()
                } || s.music.console.iter().any(|src| {
                    (if midi { &src.midi_patch } else { &src.patch })
                        .iter()
                        .any(|(_, to, _)| to == &r.id)
                }));
            let address = format!(
                "{} {}",
                if on {
                    "×"
                } else if occupied {
                    "⋯"
                } else {
                    "→"
                },
                name
            );
            detail=detail.child(tool(cx,SharedString::from(format!("link-{index}-{midi}")),address,on,move |v,_,_|{
                if occupied {
                    v.pick(patchbay::Picker::Matrix(id.clone(),patchbay::Side{input:true,midi},0),v.pointer.unwrap_or(point(px(36.),px(240.))));
                    v.send(Action::Ports);
                    return;
                }
                if v.arming||v.state.as_ref().is_none_or(|s|s.punch.is_some()||s.snap.session.transport.rolling){v.status=crate::tr("Остановите транспорт для подключения").into();return}
                if !midi&&!on{v.input=Some(link.clone());}
                v.send(Action::Console(json!({"op":if midi{"device.midi_patch"}else{"device.patch"},"route":id,"channel":0,"input":true,"port":link,"enabled":!on})));
            }).px_0().h_full().w(px(if compact{58.}else{77.})).truncate().flex_none());
        }
        if meter.is_none() {
            detail = detail.child(
                label(
                    if n == 0 {
                        crate::tr("Нет связи")
                    } else {
                        crate::tr("Нет замера")
                    },
                    MUTED,
                )
                .pl(px(3.))
                .text_size(px(11.))
                .flex_1()
                .min_w_0()
                .truncate(),
            );
        } else {
            detail = detail.child(input_plot(meter, midi, compact));
        }
        if !midi && meter.is_some() {
            let peak = meter.and_then(|m| m.peak);
            detail = detail.child(
                stack()
                    .w(px(47.))
                    .flex_none()
                    .when(!compact, |p| {
                        p.child(
                            label(number(meter.and_then(|m| m.level)), INK)
                                .text_right()
                                .text_size(px(11.))
                                .h(px(14.)),
                        )
                    })
                    .child(
                        label(
                            number(peak),
                            if peak.is_some_and(|d| d >= 0.) {
                                RED
                            } else {
                                GOLD
                            },
                        )
                        .text_right()
                        .text_size(px(11.)),
                    ),
            );
        }
        stack()
            .flex_1()
            .min_w_0()
            .h(px(if compact { 24. } else { 55. }))
            .border_1()
            .border_color(rgb(if active { 0x73a9c5 } else { 0x252525 }))
            .p(px(2.))
            .when(!compact, |c| {
                c.child(
                    label(
                        format!(
                            "{} {}",
                            if midi {
                                crate::tr("MIDI-вход")
                            } else {
                                crate::tr("Аудиовход")
                            },
                            index + 1
                        ),
                        INK,
                    )
                    .h(px(17.)),
                )
            })
            .child(detail)
    }
    fn recorder_devices(&self, cx: &Context<Self>, s: &State) -> Div {
        let all = s
            .ports
            .inputs
            .iter()
            .enumerate()
            .map(|(n, p)| (p, n, false))
            .chain(
                s.ports
                    .midi_inputs
                    .iter()
                    .enumerate()
                    .map(|(n, p)| (p, n, true)),
            )
            .collect::<Vec<_>>();
        let count = (self.dimensions.0 / if self.recorder.narrow { 264. } else { 395. })
            .floor()
            .clamp(1., 8.) as usize;
        let cell_height = if self.recorder.narrow { 26. } else { 57. };
        let height = (cell_height * all.len().div_ceil(count).max(1) as f32 + 8.)
            .min((self.dimensions.1 * 0.27).max(72.));
        let mut body = stack()
            .id("recorder-devices")
            .w_full()
            .h(px(height))
            .flex_none()
            .overflow_y_scroll()
            .border_t_1()
            .border_color(rgb(BLACK))
            .gap(px(2.))
            .p_1();
        if all.is_empty() {
            body = body.child(label(
                crate::tr("Входы JACK не найдены. Обновите список кнопкой ↻"),
                MUTED,
            ))
        }
        for group in all.chunks(count) {
            let mut line = pack().w_full().flex_none();
            for &(name, index, midi) in group {
                line = line.child(self.recorder_port(cx, s, name, index, midi));
            }
            for _ in group.len()..count {
                line = line.child(div().flex_1())
            }
            body = body.child(line);
        }
        stack().child(body)
    }
}

#[derive(Clone, Copy)]
struct Span {
    start: i64,
    length: i64,
    head: i64,
    rate: u32,
}
impl Span {
    fn new(s: &State, head: i64) -> Self {
        let rate = s.snap.session.rate;
        let length = i64::from(rate) * 120;
        let first = s.snap.session.start;
        let start = first + ((head - first).max(0) / length) * length;
        Self {
            start,
            length,
            head,
            rate,
        }
    }
    fn x(self, at: i64) -> f32 {
        ((at - self.start) as f32 / self.length as f32).clamp(0., 1.)
    }
    fn time(self, x: f32) -> i64 {
        self.start + (x.clamp(0., 1.) as f64 * self.length as f64).round() as i64
    }
    fn zone(self, cx: &Context<Live>) -> Div {
        let area = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let read = area.clone();
        let loc = self.x(self.head);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .cursor_pointer()
            .child(
                canvas(move |b, _, _| area.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let b = read.get();
                    if b.size.width > px(1.) && v.state.as_ref().is_some_and(|s| s.punch.is_none())
                    {
                        v.send(Action::Seek(self.time(
                            f32::from(e.position.x - b.left()) / f32::from(b.size.width),
                        )));
                        cx.notify()
                    }
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(loc))
                    .h_full()
                    .w(px(1.))
                    .bg(rgb(RED)),
            )
    }
    fn ruler(self, cx: &Context<Live>, width: f32) -> Div {
        let ticks = ((width - HEADERS) / 86.).clamp(2., 24.) as i64;
        let mut line = self.zone(cx);
        for i in 0..ticks {
            let at = self.start + i * self.length / ticks;
            let text = clock(at.max(0) as u64, self.rate);
            line = line.child(
                label(text.split('.').next().unwrap_or(&text).to_owned(), MUTED)
                    .absolute()
                    .left(relative(self.x(at)))
                    .pl(px(2.))
                    .text_size(px(10.))
                    .border_l_1()
                    .border_color(rgb(0x282828)),
            );
        }
        line
    }
    fn track(
        self,
        cx: &Context<Live>,
        areas: Vec<(i64, i64, bool)>,
        color: u32,
        take: Option<i64>,
    ) -> Div {
        let zone = self.zone(cx);
        let mut cols = Vec::new();
        for (start, end, muted) in areas {
            if start >= self.start + self.length || end <= self.start {
                continue;
            }
            cols.push((
                self.x(start),
                self.x(end),
                if muted { 0x666666 } else { color },
            ));
        }
        if let Some(start) = take
            && self.head > start
        {
            cols.push((self.x(start), self.x(self.head), 0xcf4541))
        }
        let pos = self.x(self.head);
        zone.bg(rgb(0x383838)).child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let width = f32::from(b.size.width);
                    let unit = 1. / w.scale_factor();
                    let x = |pos: f32| ((pos * width / unit).round() * unit).min(width);
                    let mut paint = |a: f32, z: f32, c: u32| {
                        w.paint_quad(fill(
                            Bounds::new(
                                b.origin + point(px(x(a)), px(0.)),
                                size(px((x(z) - x(a) - unit).max(unit)), b.size.height),
                            ),
                            rgb(c),
                        ));
                    };
                    for (lo, hi, c) in cols {
                        paint(lo, hi, c)
                    }
                    paint(pos, pos, RED)
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}
impl Live {
    fn rec_row(
        &self,
        cx: &Context<Self>,
        s: &State,
        r: &Strip,
        n: usize,
        span: Span,
        areas: Vec<(i64, i64, bool)>,
    ) -> Div {
        let id = r.id.clone();
        let p = id.clone();
        let title = id.clone();
        let active = self.armed_for(&id);
        let take = if active { s.punch } else { None };
        let m = s.snap.session.transport.analysis.as_deref();
        let monitor = m
            .and_then(|m| m.monitoring.get(&id))
            .copied()
            .unwrap_or(r.monitor_state);
        let raw = m.and_then(|m| m.channels.get(&r.id)).and_then(|levels| {
            levels
                .iter()
                .flatten()
                .copied()
                .reduce(f32::max)
                .map(f64::from)
        });
        let patch = if r.midi_track {
            r.midi_external_in
                .first()
                .map_or_else(|| "MIDI".to_owned(), |(_, name)| name.clone())
        } else if let Some(ports) = mixer::take_ports(r) {
            format!(
                "{}…{}",
                mixer::audio_port_name(ports[0]),
                mixer::audio_port_name(ports[ports.len() - 1])
            )
        } else if let Some((_, name)) = r.external_in.first() {
            mixer::audio_port_name(name).to_owned()
        } else if r.input.is_empty() {
            "−".to_owned()
        } else {
            r.input.clone()
        };
        let color = tint(mixer::color(r), 0x969696, 67);
        let head = row()
            .flex_none()
            .w(px(HEADERS))
            .h_full()
            .gap(px(1.))
            .items_center()
            .child(self.arm_button(cx, r, false))
            .child(self.switch(cx, r, false, true).w(px(20.)))
            .child(self.port_button(cx, &id, true, field(patch).w(px(72.)).truncate()))
            .child(
                field(crate::tr("П"))
                    .w(px(19.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.playlists_at(&p, e.position);
                            cx.stop_propagation();
                            cx.notify()
                        }),
                    ),
            )
            .child(
                label(r.name.clone(), INK)
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .pl(px(3.))
                    .truncate()
                    .cursor_pointer()
                    .bg(rgb(if self.selected == id {
                        0x545e68
                    } else {
                        0x343434
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.select_header(&title, e);
                            if e.click_count == 2 {
                                v.show(Page::Editor);
                                v.choose(&title)
                            }
                            cx.notify();
                        }),
                    ),
            )
            .child(
                Self::monitor_button(cx, r, monitor, 1, false)
                    .w(px(39.))
                    .flex_none(),
            )
            .child(
                Self::monitor_button(cx, r, monitor, 2, false)
                    .w(px(39.))
                    .flex_none(),
            )
            .child(
                row()
                    .w(px(58.))
                    .h(px(9.))
                    .flex_none()
                    .child(fill_bar(raw, None)),
            )
            .child(
                label((n + 1).to_string(), INK)
                    .h_full()
                    .w(px(18.))
                    .text_center()
                    .bg(rgb(color)),
            );
        row()
            .gap(px(0.))
            .h(px(H))
            .w_full()
            .flex_none()
            .border_b_1()
            .border_color(rgb(BLACK))
            .child(head)
            .child(span.track(cx, areas, color, take))
    }
}

impl Live {
    fn recorder_actions(&self, cx: &Context<Self>, s: &State) -> Div {
        let rec = s.punch.is_some();
        let monitor = s.music.session_monitor;
        let mode = |key: &'static str, text: &'static str, bit: u8| {
            tool(cx, key, text, monitor & bit != 0, move |v, _, _| {
                v.send(Action::Music(
                    json!({"op":"transport.monitor","choice":monitor^bit}),
                ))
            })
            .w(px(82.))
            .px_0()
        };
        let name = self
            .record_targets
            .first()
            .and_then(|id| s.music.console.iter().find(|r| &r.id == id))
            .map_or(crate::tr("Новая дорожка"), |r| r.name.as_str());
        let target = s.punch.map_or_else(
            || {
                if self.record_targets.len() > 1 {
                    crate::i18n::message(
                        "Дорожек · {}",
                        &[format_args!("{}", self.record_targets.len())],
                    )
                } else {
                    name.to_owned()
                }
            },
            |at| {
                clock(
                    (self.display_sample - at).max(0) as u64,
                    s.snap.session.rate,
                )
            },
        );
        let takes = stack()
            .w(px(164.))
            .flex_none()
            .child(
                pack().child(field(target).flex_1().truncate()).child(
                    tool(
                        cx,
                        "rec-arm-connected",
                        crate::tr("Все"),
                        false,
                        |v, _, _| v.arm_connected(),
                    )
                    .w(px(42.))
                    .px_0(),
                ),
            )
            .child(
                pack()
                    .child(
                        tool(
                            cx,
                            "rec-do",
                            if rec {
                                crate::tr("■ Стоп")
                            } else {
                                crate::tr("● Запись")
                            },
                            rec,
                            |v, _, _| v.record(),
                        )
                        .flex_1()
                        .bg(rgb(0x863738)),
                    )
                    .child(
                        tool(
                            cx,
                            "rec-disarm",
                            crate::tr("Снять"),
                            false,
                            |v, _, _| {
                                if let Err(msg) = v.set_take_target("") {
                                    v.status = msg;
                                }
                            },
                        )
                        .w(px(62.)),
                    ),
            );
        let mon = stack()
            .flex_none()
            .child(
                tool(
                    cx,
                    "rec-auto",
                    crate::tr("Автовход"),
                    s.music.auto_input,
                    |v, _, _| v.transport_switch(9),
                )
                .w_full(),
            )
            .child(
                pack()
                    .child(mode("rec-in", crate::tr("Все со входа"), 1))
                    .child(mode("rec-out", crate::tr("Все с диска"), 2)),
            );
        let lists = stack()
            .w(px(235.))
            .flex_none()
            .child(tool(
                cx,
                "rec-all",
                crate::tr("Создать плейлист для всех дорожек"),
                false,
                |v, _, _| v.start_set("all", "new"),
            ))
            .child(tool(
                cx,
                "rec-armed",
                crate::tr("Плейлист для готовой к записи"),
                false,
                |v, _, _| v.start_set("armed", "new"),
            ));
        let right = stack()
            .flex_none()
            .child(tool(
                cx,
                "rec-reset",
                crate::tr("Сбросить пики"),
                false,
                |v, _, _| {
                    let _ = v.recorder.reset(Page::Recorder);
                },
            ))
            .child(
                pack()
                    .child(tool(
                        cx,
                        "rec-size",
                        crate::tr("Компактно"),
                        self.recorder.narrow,
                        |v, _, _| v.recorder.narrow = !v.recorder.narrow,
                    ))
                    .child(tool(cx, "rec-up", "↻", false, |v, _, _| {
                        v.send(Action::Ports)
                    })),
            );
        let mut center = stack().flex_1().min_w_0();
        if self.dimensions.0 > 875. {
            center = center.child(self.port_button_local(cx)).child(
                pack()
                    .child(tool(
                        cx,
                        "rec-add",
                        crate::tr("+ Дорожка"),
                        false,
                        |v, _, _| v.add_channels(None),
                    ))
                    .when(self.recorder.spill.is_some(), |b| {
                        b.child(tool(
                            cx,
                            "rec-every",
                            crate::tr("Все"),
                            true,
                            |v, _, _| v.recorder.spill = None,
                        ))
                    })
                    .when(s.cues.is_some(), |b| {
                        b.child(tool(
                            cx,
                            "rec-log",
                            crate::tr("Реплики"),
                            self.recorder.journal,
                            |v, _, _| v.recorder.journal = !v.recorder.journal,
                        ))
                    }),
            );
        }
        let available = self.recorder.remaining(s, &self.record_targets);
        let duration = match available {
            Some(seconds) if seconds > 86400 => crate::tr(">24 ч").to_owned(),
            Some(seconds) => format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            ),
            None => "—".into(),
        };
        pack()
            .flex_none()
            .h(px(46.))
            .px_1()
            .gap(px(5.))
            .child(takes)
            .child(mon)
            .child(lists)
            .child(center)
            .when(self.dimensions.0 > 1120., |p| {
                p.child(
                    stack()
                        .flex_none()
                        .items_center()
                        .w(px(100.))
                        .child(label(crate::tr("Место на диске"), MUTED))
                        .child(label(
                            duration,
                            if available.is_some_and(|s| s < 300) {
                                RED
                            } else {
                                INK
                            },
                        )),
                )
            })
            .child(right)
    }
    fn port_button_local(&self, cx: &Context<Self>) -> Div {
        let input = self.input.as_deref().unwrap_or(crate::tr("Выбрать"));
        field(crate::i18n::message(
            "Моно   ·   {input}    ▾",
            &[format_args!("{input}")],
        ))
        .max_w(px(280.))
        .truncate()
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, e: &MouseDownEvent, _, cx| {
                v.transport_ports(true, e.position);
                cx.stop_propagation();
                cx.notify()
            }),
        )
    }
    pub(super) fn recorder(&self, cx: &Context<Self>, s: &State) -> Div {
        let span = Span::new(s, self.visible_head(self.display_sample));
        let journal = self.recorder.journal && s.cues.is_some() && self.dimensions.0 > 875.;
        let mut list = stack()
            .id("rec-tracks")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll();
        let mut areas = HashMap::<&str, Vec<_>>::new();
        for r in s.regions.iter() {
            areas
                .entry(&r.track_id)
                .or_default()
                .push((r.start, r.start + r.length, r.muted))
        }
        for clip in &s.music.clips {
            areas
                .entry(&clip.track)
                .or_default()
                .push((clip.frame, clip.end_frame, clip.muted))
        }
        for (i, r) in self.recorder.visible_routes(s) {
            list = list.child(self.rec_row(
                cx,
                s,
                r,
                i,
                span,
                areas.remove(r.id.as_str()).unwrap_or_default(),
            ));
        }
        list = list.child(
            stack()
                .min_h(px(64.))
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(rgb(0x919191))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, e: &MouseDownEvent, _, cx| {
                        if e.click_count == 2 {
                            v.add_channels(Some(e.position));
                            cx.notify()
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, e: &MouseDownEvent, _, cx| {
                        v.add_channels(Some(e.position));
                        cx.notify()
                    }),
                )
                .child(label("+", 0x656565).text_size(px(40.)).h(px(44.)))
                .child(label(
                    crate::tr("Двойной щелчок или правая кнопка — добавить дорожку"),
                    0x8e8e8e,
                )),
        );
        let grid = stack()
            .h_full()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                row()
                    .gap(px(0.))
                    .h(px(16.))
                    .flex_none()
                    .child(div().w(px(HEADERS)).flex_none())
                    .child(span.ruler(cx, self.dimensions.0 - if journal { 304. } else { 0. })),
            )
            .child(list);
        stack()
            .flex_1()
            .min_h_0()
            .bg(rgb(BAR))
            .child(self.recorder_actions(cx, s))
            .child(row().flex_1().min_h_0().child(grid).when(journal, |b| {
                b.child(
                    stack()
                        .h_full()
                        .w(px(304.))
                        .flex_none()
                        .child(self.dialogue(cx, s)),
                )
            }))
            .child(self.recorder_devices(cx, s))
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Inputs, Page, Span, Value, json, mpsc};
    #[test]
    fn tape_ruler_and_track_share_the_same_time_base() {
        let span = Span {
            start: 96000,
            length: 120 * 48000,
            head: 120000,
            rate: 48000,
        };
        for frame in [96000, 124050, 576000, 2_045_500, 5_855_998] {
            assert!((span.time(span.x(frame)) - frame).abs() <= 1);
        }
        assert_eq!(span.time(-0.2), span.start);
        assert_eq!(span.time(1.2), span.start + span.length);
    }
    #[test]
    fn only_a_visible_recorder_consumes_input_frames() {
        let (tx, rx) = mpsc::sync_channel(2);
        let mut inputs = Inputs::default();
        inputs.sync(false, &tx);
        assert!(rx.try_recv().is_err());
        assert!(inputs.reset(Page::Editor).is_err());
        inputs.sync(true, &tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::InputLevels(Some(false)))
        ));
        let data = json!({"samples":480000,"levels":[["in",0.5,1.0],["keys",65]]});
        assert!(inputs.receive(data.clone()));
        let m = &inputs.meters["in"];
        assert!((m.level.unwrap() + 6.0206).abs() < 0.0001);
        assert_eq!(m.peak, Some(0.));
        assert_eq!(inputs.meters["keys"].mask, 65);
        inputs.reset(Page::Recorder).unwrap();
        inputs.sync(true, &tx);
        assert!(matches!(rx.try_recv(), Ok(Action::InputLevels(Some(true)))));
        inputs.receive(Value::Null);
        inputs.sync(false, &tx);
        assert!(matches!(rx.try_recv(), Ok(Action::InputLevels(None))));
        assert!(!inputs.receive(data));
        assert!(inputs.meters.is_empty());
    }
}
