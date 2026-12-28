// SPDX-License-Identifier: GPL-3.0-or-later
//! Native timing statistics and load deflection adapted from
//! gtk2_ardour/plugin_dspload_ui.cc and plugin_dspload_window.cc at
//! 22ed8656c2533e325322ff11831448e5123e0d4b. Copyright (C) 2018 Robin Gareus.
//! The scale is logarithmic in elapsed time, not equivalent to CPU percentage.
use super::*;
use auxiliary::Chrome;
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Order {
    #[default]
    Route,
    Peak,
    Mean,
}

#[derive(Deserialize)]
struct Reading {
    slot: String,
    us: Option<[f64; 4]>,
}
#[derive(Deserialize)]
struct Frame {
    cycle_us: u32,
    rows: Vec<Reading>,
    reset: bool,
}

#[derive(Default)]
pub(super) struct Monitor {
    pub panel: auxiliary::Panel<Loads>,
    order: Order,
    data: Option<Frame>,
    epoch: u64,
    resets: u64,
    waiting: bool,
    pending: bool,
    subscribed: bool,
    pause: bool,
    clear: Option<String>,
    last: Option<Instant>,
    error: bool,
}

fn paused(s: &State) -> bool {
    s.snap.session.transport.exporting() || s.punch.is_some()
}
fn inserts(s: &State) -> impl Iterator<Item = (&Strip, &Slot)> {
    s.music.console.iter().flat_map(|r| {
        r.slots
            .iter()
            .filter(|p| matches!(p.kind.as_str(), "fx" | "instrument"))
            .map(move |p| (r, p))
    })
}

type Item<'a> = (&'a Strip, &'a Slot, Option<[f64; 4]>);
impl Monitor {
    pub(super) fn configure(&mut self, a: &Value) -> Result<(), String> {
        self.order = serde_json::from_value(a["sort"].clone())
            .map_err(|_| crate::tr("Порядок измерений"))?;
        self.panel.visible = a["visible"]
            .as_bool()
            .ok_or(crate::tr("Показывать замеры?"))?;
        Ok(())
    }
    pub(super) fn clear(&mut self, s: &State, slot: &str) -> Result<(), String> {
        if !self.panel.visible || paused(s) {
            return Err(crate::tr("Откройте замеры вне записи и экспорта").into());
        }
        if !slot.is_empty() && !inserts(s).any(|(_, p)| p.id == slot) {
            return Err(crate::tr("Вставка не найдена").into());
        }
        if self.clear.is_some() {
            return Err(crate::tr("Дождитесь сброса статистики").into());
        }
        self.clear = Some(if slot.is_empty() {
            "*".into()
        } else {
            slot.into()
        });
        Ok(())
    }
    pub(super) fn sync(
        &mut self,
        cx: &mut Context<Live>,
        s: Option<&State>,
        closing: bool,
        tx: &SyncSender<Action>,
    ) {
        self.panel.sync(cx, s, closing);
        self.pause = s.is_none_or(paused);
        if closing || s.is_none() {
            self.data = None;
            self.waiting = false;
            self.subscribed = false;
            self.clear = None;
            self.pending = false;
            return;
        }
        let active = self.panel.visible && !self.pause;
        if !active {
            self.data = None;
            self.clear = None;
            self.last = None;
        }
        if self.waiting {
            return;
        }
        if !active {
            if self.subscribed && tx.try_send(Action::Load(Value::Null)).is_ok() {
                self.waiting = true;
                self.subscribed = false;
            }
            return;
        }
        if let Some(last) = self.last {
            let interval = if self.pending {
                25
            } else if self.clear.is_some() {
                0
            } else {
                1000
            };
            if last.elapsed() < Duration::from_millis(interval) {
                return;
            }
        }
        let clear = if self.pending {
            ""
        } else {
            self.clear.as_deref().unwrap_or("")
        };
        if tx.try_send(Action::Load(json!({"clear":clear}))).is_ok() {
            if !self.pending {
                self.clear = None
            }
            self.last = Some(Instant::now());
            self.waiting = true;
            self.subscribed = true;
        }
    }
    pub(super) fn receive(&mut self, a: Value) -> bool {
        self.waiting = false;
        self.pending = a["pending"] == true;
        if self.pending {
            self.subscribed = true;
            return false;
        }
        if !self.subscribed || a["paused"] == true {
            self.data = None;
            self.error = false;
            self.subscribed = false;
            return true;
        }
        self.data = serde_json::from_value::<Frame>(a)
            .ok()
            .filter(|f| f.cycle_us > 0);
        self.error = self.data.is_none();
        if let Some(frame) = &self.data {
            self.epoch += 1;
            self.resets += u64::from(frame.reset);
        }
        true
    }
    pub(super) fn status(&self) -> Value {
        let mut v = self.panel.status();
        v["sort"] = json!(self.order);
        v["sequence"] = json!(self.epoch);
        v["resets"] = json!(self.resets);
        v["paused"] = json!(self.pause);
        v["error"] = json!(self.error);
        v["ready"] = json!(self.panel.visible && !self.pause && self.data.is_some());
        v
    }
    pub(super) fn frame(&self, s: &State) -> Result<Value, String> {
        let Some(f) = self
            .data
            .as_ref()
            .filter(|_| self.panel.visible && !paused(s))
        else {
            return Err(crate::tr("Нет готового замера").into());
        };
        let items: Vec<_> = self
            .items(s)
            .into_iter()
            .map(|(r, p, v)| {
                json!({
                    "route":r.id,"slot":p.id,"name":p.name,"track":r.name,"enabled":p.enabled,"us":v
                })
            })
            .collect();
        Ok(json!({"cycle_us":f.cycle_us,"sequence":self.epoch,"rows":items}))
    }
    fn items<'a>(&self, s: &'a State) -> Vec<Item<'a>> {
        let readings: HashMap<_, _> = self
            .data
            .iter()
            .flat_map(|f| &f.rows)
            .map(|p| (p.slot.as_str(), p.us))
            .collect();
        let mut rows: Vec<_> = inserts(s)
            .map(|(r, p)| (r, p, readings.get(p.id.as_str()).copied().flatten()))
            .collect();
        if self.order != Order::Route {
            let index = if self.order == Order::Peak { 1 } else { 2 };
            let key = |v: &Option<[f64; 4]>| v.map_or(f64::INFINITY, |t| t[index]);
            rows.sort_by(|x, y| key(&x.2).total_cmp(&key(&y.2)));
        }
        rows
    }
}

struct Scale {
    cycle: f64,
    base: f64,
}
impl Scale {
    fn new(us: u32) -> Self {
        let cycle = f64::from(us.max(1));
        Self {
            cycle,
            base: (cycle / 2000.).max(1.),
        }
    }
    fn frac(&self, us: f64) -> f32 {
        (((us.max(0.) * self.base / self.cycle).ln_1p() * 8.) / (9. * self.base.ln_1p())).min(1.)
            as f32
    }
    fn tick(&self, i: usize) -> f64 {
        ((i as f64) * self.base.ln_1p() / 8.).exp_m1() * self.cycle / self.base
    }
    fn graph(&self, ui: Chrome, width: f32, values: Option<[f64; 4]>) -> Div {
        let mut area = div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(47.))
            .overflow_hidden();
        let mut bar = div()
            .relative()
            .h(px(26.))
            .w_full()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(rgb(if values.is_some() { 0x305d30 } else { 0x2d3031 }));
        if let Some([low, high, mean, dev]) = values {
            let band = |a: f32, b: f32, y: f32, h: f32, color: u32| {
                div()
                    .absolute()
                    .left(px(a * width))
                    .top(px(y))
                    .w(px(((b - a) * width).max(1.)))
                    .h(px(h))
                    .bg(rgb(color))
            };
            bar = bar
                .child(band(6.5 / 9., 8. / 9., 0., 26., 0x605e36))
                .child(band(8. / 9., 1., 0., 26., 0x643231))
                .child(band(self.frac(low), self.frac(high), 3., 20., 0x42c93c))
                .child(band(
                    self.frac(mean - dev),
                    self.frac(mean + dev),
                    7.,
                    12.,
                    0x207629,
                ))
                .child(band(self.frac(mean), self.frac(mean), 0., 26., 0xffffff));
        }
        for i in 0..=8 {
            let left = width * i as f32 / 9.;
            if i > 0 {
                bar = bar.child(
                    div()
                        .absolute()
                        .left(px(left))
                        .w(px(1.))
                        .h_full()
                        .bg(rgba(0xffffff74)),
                );
            }
            if width < 315. && i % 2 != 0 {
                continue;
            }
            let tick = self.tick(i) / 1000.;
            let text = if i == 0 {
                "0".into()
            } else if tick > 10. {
                format!("{tick:.1}")
            } else {
                format!("{tick:.2}")
            };
            area = area.child(
                label(text.replace('.', ","), ui.text)
                    .absolute()
                    .top(px(27.))
                    .left(px((left - 13.).max(0.)))
                    .text_size(px(10.)),
            );
        }
        area.child(bar)
    }
}

pub(super) struct Loads {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    first: usize,
}

impl auxiliary::Companion for Loads {
    const TITLE: &'static str = "Radour · Загрузка процессора плагинами";
    const MIN: (f32, f32) = (482., 205.);
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.loads.panel
    }
    fn initial(s: &State) -> (f32, f32) {
        (640., (inserts(s).count().clamp(2, 7) * 81 + 62) as f32)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            first: 0,
        }
    }
}

impl Loads {
    fn with_live(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Live)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                action(v);
                cx.notify();
            }
        });
    }
    fn clear(&self, cx: &mut Context<Self>, id: &str) {
        self.with_live(cx, |v| {
            if let Some(s) = v.state.as_ref()
                && let Err(e) = v.loads.clear(s, id)
            {
                v.status = e
            }
        });
    }
    fn contents(
        &mut self,
        ui: Chrome,
        cx: &Context<Self>,
        s: &State,
        m: &Monitor,
        w: &Window,
    ) -> Div {
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        let visible = capacity(height);
        let items = m.items(s);
        let cap = items.len().saturating_sub(visible);
        self.first = self.first.min(cap);
        let first = self.first;
        let button = |title: &'static str, on: bool| {
            ui.control(title, on)
                .text_size(px(11.))
                .whitespace_nowrap()
                .h(px(22.))
                .px(px(5.))
        };
        let cycle = m.data.as_ref().map(|f| f.cycle_us);
        let scale = Scale::new(cycle.unwrap_or(0));
        let status = if m.pause {
            crate::tr("Приостановлено").into()
        } else if m.error {
            crate::tr("Ошибка замера").into()
        } else if items.is_empty() {
            crate::tr("Нет вставок").into()
        } else if let Some(us) = cycle {
            crate::i18n::message(
                "{}–{} из {}  ·  цикл {:.2} мс",
                &[
                    format_args!("{}", first + 1),
                    format_args!("{}", (first + visible).min(items.len())),
                    format_args!("{}", items.len()),
                    format_args!("{:.2}", us as f64 / 1000.),
                ],
            )
            .replace('.', ",")
        } else {
            crate::tr("Ожидание…").into()
        };
        let mut rows = stack()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                if d != 0. {
                    v.first = if d > 0. {
                        first.saturating_sub(1)
                    } else {
                        (first + 1).min(cap)
                    };
                    cx.notify()
                }
            }));
        for (r, p, values) in items.into_iter().skip(first).take(visible) {
            let mut numbers = stack().w(px(123.)).flex_none();
            for (i, name) in [
                crate::tr("Минимум"),
                crate::tr("Максимум"),
                crate::tr("Среднее"),
                crate::tr("Стд. откл."),
            ]
            .iter()
            .enumerate()
            {
                let reading = values.map_or_else(
                    || "—".into(),
                    |us| {
                        let ms = us[i] / 1000.;
                        if i < 2 {
                            format!("{ms:.2}")
                        } else {
                            format!("{ms:.3}")
                        }
                        .replace('.', ",")
                    },
                );
                numbers = numbers.child(
                    pack()
                        .h(px(15.))
                        .w_full()
                        .child(label(*name, ui.text).text_size(px(11.)))
                        .child(
                            label(
                                crate::i18n::message("{reading} мс", &[format_args!("{reading}")]),
                                ui.text,
                            )
                            .flex_1()
                            .text_size(px(11.))
                            .text_right(),
                        ),
                );
            }
            let id = p.id.clone();
            rows = rows.child(
                stack()
                    .w_full()
                    .h(px(81.))
                    .flex_none()
                    .px(px(6.))
                    .border_b_1()
                    .border_color(rgb(ui.edge))
                    .child(
                        label(
                            format!("{}  ·  {}", r.name, p.name),
                            if p.enabled { ui.text } else { ui.sub },
                        )
                        .truncate()
                        .w_full()
                        .text_size(px(11.))
                        .h(px(17.)),
                    )
                    .child(
                        pack()
                            .items_center()
                            .h(px(62.))
                            .w_full()
                            .gap(px(6.))
                            .child(numbers)
                            .child(scale.graph(ui, (width - 223.).max(60.), values))
                            .child(
                                button(crate::tr("Сбросить"), false)
                                    .w(px(68.))
                                    .flex_none()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |v, _, _, cx| v.clear(cx, &id)),
                                    ),
                            ),
                    ),
            );
        }
        let mut foot = pack().h(px(32.)).w_full().items_center().px(px(4.));
        for (order, name) in [
            (Order::Route, crate::tr("По каналам")),
            (Order::Peak, crate::tr("По максимуму")),
            (Order::Mean, crate::tr("По среднему")),
        ] {
            foot = foot.child(button(name, m.order == order).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    v.first = 0;
                    v.with_live(cx, |l| l.loads.order = order);
                }),
            ));
        }
        let right = button(crate::tr("Обнулить статистику"), false).on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, _, _, cx| v.clear(cx, "")),
        );
        let head = ui
            .bar(30.)
            .child(ui.title(crate::tr("Загрузка процессора плагинами")))
            .child(label(status, ui.sub).text_size(px(11.)))
            .child(ui.close());
        stack().size_full().child(head).child(rows).child(
            foot.child(div().flex_1()).child(right).child(
                label("◢", ui.sub)
                    .w(px(17.))
                    .text_right()
                    .on_mouse_down(MouseButton::Left, |_, w, _| {
                        w.start_window_resize(ResizeEdge::BottomRight)
                    }),
            ),
        )
    }
}
fn capacity(height: f32) -> usize {
    ((height - 62.) / 81.).floor().max(1.) as usize
}

impl Render for Loads {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(0x3c3c3c))
            .text_color(rgb(INK))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                let count = capacity(f32::from(w.viewport_size().height));
                match k.keystroke.key.as_str() {
                    "escape" => w.remove_window(),
                    "space" if !k.is_held => v.with_live(cx, Live::toggle),
                    "up" => v.first = v.first.saturating_sub(1),
                    "down" => v.first = v.first.saturating_add(1),
                    "pageup" => v.first = v.first.saturating_sub(count),
                    "pagedown" => v.first = v.first.saturating_add(count),
                    "home" => v.first = 0,
                    "end" => v.first = usize::MAX,
                    _ => return,
                }
                cx.notify()
            }));
        if let Some(owner) = self.owner.upgrade() {
            let v = owner.read(cx);
            if let Some(s) = v.state.as_ref() {
                let ui = Chrome::from_live(v);
                body = body
                    .bg(rgb(ui.panel))
                    .text_color(rgb(ui.text))
                    .child(self.contents(ui, cx, s, &v.loads, w))
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::Scale;
    #[test]
    fn native_tick_positions_and_overrun() {
        for n in [500, 1333, 10667, 21333, 85333] {
            let s = Scale::new(n);
            for i in 0..=8 {
                assert!((s.frac(s.tick(i)) - i as f32 / 9.).abs() < 1e-6);
            }
            assert!((s.tick(8) - n as f64).abs() < 1e-6);
            assert_eq!(s.frac(-4.), 0.);
            assert_eq!(s.frac(50. * n as f64), 1.);
        }
        let s = Scale::new(21333);
        assert!((s.tick(4) / 1000. - 4.83).abs() < 0.01);
    }
}
