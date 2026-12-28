// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-03. See tools/lab/engine/rta.inc.h for the shared native analyzer.
//! The logarithmic view and channel overlay follow Robin Gareus, 2025,
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/rta_window.cc#L574-L807
use super::*;
use auxiliary::Chrome;
use daw_control::engine::SpectrumTrace;

const SPEED: [(&str, &str); 5] = [
    ("rapid", "Мгновенно"),
    ("fast", "Быстро"),
    ("moderate", "Умеренно"),
    ("slow", "Медленно"),
    ("noise", "Шум"),
];
const WARP: [(&str, &str); 3] = [("bark", "Барк"), ("medium", "Средняя"), ("high", "Сильная")];
#[derive(Clone, PartialEq, Eq)]
struct Plan {
    routes: Vec<String>,
    speed: usize,
    warp: usize,
}
impl Default for Plan {
    fn default() -> Self {
        Self {
            routes: vec![],
            speed: 2,
            warp: 1,
        }
    }
}
#[derive(Default)]
pub(super) struct Analyzer {
    panel: auxiliary::Panel<Graph>,
    pause: bool,
    plan: Plan,
    previous: Option<Plan>,
    token: u64,
    seq: u64,
    frame: Option<Arc<SpectrumTrace>>,
    error: bool,
}
impl Analyzer {
    pub fn visible(&self) -> bool {
        self.panel.visible
    }
    pub fn selected(&self, id: &str) -> bool {
        self.visible() && self.plan.routes.iter().any(|r| r == id)
    }
    pub fn status(&self) -> Value {
        let mut v = self.panel.status();
        v["routes"] = json!(self.plan.routes);
        v["speed"] = json!(SPEED[self.plan.speed].0);
        v["warp"] = json!(WARP[self.plan.warp].0);
        v["pause"] = json!(self.pause);
        v["seq"] = json!(self.seq);
        v["ready"] = json!(self.frame.is_some());
        v["error"] = json!(self.error);
        v
    }
    pub fn data(&self) -> Result<Value, String> {
        let frame = self
            .frame
            .as_ref()
            .filter(|_| self.visible())
            .ok_or(crate::tr("Спектр ещё не получен"))?;
        Ok(json!({"seq":self.seq,"hz":frame.hz,"tenths":frame.tenths,"pause":self.pause}))
    }
    pub fn toggle(&mut self) {
        self.panel.visible = !self.panel.visible;
        self.pause = false;
    }
    pub fn configure(&mut self, a: &Value, s: &State) -> Result<(), String> {
        let speed = SPEED
            .iter()
            .position(|v| a["speed"] == v.0)
            .ok_or(crate::tr("Скорость"))?;
        let warp = WARP
            .iter()
            .position(|v| a["warp"] == v.0)
            .ok_or(crate::tr("Деформация"))?;
        let pause = a["pause"].as_bool().ok_or(crate::tr("Пауза"))?;
        let visible = a["visible"].as_bool().ok_or(crate::tr("Видимость"))?;
        let mut plan = Plan {
            routes: vec![],
            speed,
            warp,
        };
        for id in a["routes"].as_array().ok_or(crate::tr("Полосы"))? {
            let id = id.as_str().ok_or(crate::tr("Нет полосы"))?;
            if !s
                .music
                .console
                .iter()
                .any(|r| r.id == id && !r.master && r.outputs > 0)
                || plan.routes.iter().any(|r| r == id)
                || plan.routes.len() >= 7
            {
                return Err(crate::tr(
                    "Выберите до семи разных звуковых полос, мастер включён автоматически",
                )
                .into());
            }
            plan.routes.push(id.to_owned());
        }
        if pause && visible && (self.plan != plan || self.frame.is_none()) {
            return Err(crate::tr("Дождитесь спектра выбранных полос перед заморозкой").into());
        }
        if self.plan != plan {
            self.frame = None
        }
        self.plan = plan;
        self.panel.visible = visible;
        self.pause = pause && visible;
        Ok(())
    }
    pub fn sync(
        &mut self,
        cx: &mut Context<Live>,
        s: Option<&State>,
        closing: bool,
        tx: &SyncSender<Action>,
    ) {
        self.panel.sync(cx, s, closing);
        let running = self.panel.visible && !closing && s.is_some();
        if let Some(s) = s.filter(|_| running) {
            let strips = &s.music.console;
            let old = self.plan.routes.len();
            self.plan
                .routes
                .retain(|id| strips.iter().any(|r| &r.id == id && r.outputs > 0));
            if old != self.plan.routes.len() {
                self.pause = false;
            }
        } else {
            self.frame = None;
            self.pause = false;
        }
        if self.previous.as_ref() == (running && !self.pause).then_some(&self.plan) {
            return;
        }
        let token = self.token.wrapping_add(1);
        let active = running && !self.pause;
        let request = if let Some(s) = s.filter(|_| active) {
            let mut ids: Vec<&str> = s
                .music
                .console
                .iter()
                .filter(|r| r.master)
                .map(|r| r.id.as_str())
                .collect();
            ids.extend(self.plan.routes.iter().map(String::as_str));
            json!({"routes":ids,"speed":self.plan.speed,"warp":self.plan.warp,"token":token})
        } else {
            Value::Null
        };
        if tx.try_send(Action::Spectrum(request)).is_ok() {
            self.token = token;
            self.error = false;
            self.previous = active.then(|| self.plan.clone());
            if !self.pause {
                self.frame = None;
            }
        }
    }
    pub fn failed(&mut self, token: u64) {
        if token == self.token && self.visible() {
            self.error = true;
        }
    }
    pub fn receive(&mut self, frame: Box<SpectrumTrace>) -> bool {
        if self.pause
            || !self.visible()
            || self.token != frame.token
            || frame.hz.is_empty()
            || frame.tenths.values().any(|v| v.len() != frame.hz.len())
        {
            return false;
        }
        self.frame = Some(Arc::from(frame));
        self.seq = self.seq.wrapping_add(1);
        true
    }
}
impl Live {
    pub(super) fn spectrum_button(&self, cx: &Context<Self>, r: &Strip) -> Stateful<Div> {
        let id = r.id.clone();
        let master = r.master;
        tool(
            cx,
            SharedString::from(format!("spectrum-{id}")),
            "RTA",
            if master {
                self.rta.visible()
            } else {
                self.rta.selected(&id)
            },
            move |v, _, _| {
                if master {
                    v.rta.toggle();
                    return;
                }
                let adding = !v.rta.selected(&id);
                if let Some(i) = v.rta.plan.routes.iter().position(|p| p == &id) {
                    if !adding {
                        v.rta.plan.routes.remove(i);
                    }
                } else if v.rta.plan.routes.len() < 7 {
                    v.rta.plan.routes.push(id.clone());
                } else {
                    v.status = crate::tr("Одновременно доступны мастер и семь полос").into();
                    return;
                }
                v.rta.pause = false;
                v.rta.panel.visible = true;
            },
        )
        .text_size(px(10.))
        .w(px(25.))
        .px_0()
    }
}
struct Graph {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    hover: Option<f32>,
    menu: Option<bool>,
    depth: f32,
}
impl auxiliary::Companion for Graph {
    const TITLE: &'static str = "Radour · Анализатор в реальном времени";
    const MIN: (f32, f32) = (424., 224.);
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.rta.panel
    }
    fn initial(_: &State) -> (f32, f32) {
        (640., 326.)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            hover: None,
            menu: None,
            depth: 60.,
        }
    }
}

const MARGIN: f32 = 32.;
fn log_x(hz: f32) -> f32 {
    (hz / 20.).log10() / 3.
}
fn hz_at(x: f32) -> f32 {
    20. * 1000f32.powf(x)
}
/// Read the same straight segments as the canvas, in logarithmic x.
fn peak_at(frame: &SpectrumTrace, x: f32) -> Option<f32> {
    if frame.hz.is_empty() {
        return None;
    }
    let i = frame
        .hz
        .partition_point(|h| *h < hz_at(x))
        .min(frame.hz.len() - 1);
    let j = i.saturating_sub(1);
    let lo = log_x(frame.hz[j]);
    let hi = log_x(frame.hz[i]);
    let t = if hi <= lo {
        0.
    } else {
        ((x - lo) / (hi - lo)).clamp(0., 1.)
    };
    frame
        .tenths
        .values()
        .filter_map(|row| {
            let a = *row.get(j)? as f32;
            let b = *row.get(i)? as f32;
            Some((a + (b - a) * t) * 0.1)
        })
        .reduce(f32::max)
}
fn plot(
    frame: &SpectrumTrace,
    lines: &[(String, u32)],
    depth: f32,
    b: Bounds<Pixels>,
    w: &mut Window,
) {
    let wh = f32::from(b.size.width);
    let ht = f32::from(b.size.height);
    for (id, color) in lines {
        let Some(row) = frame.tenths.get(id) else {
            continue;
        };
        let mut line = PathBuilder::stroke(px(0.85));
        let mut fill = PathBuilder::fill();
        let mut last = None;
        for (&freq, &db) in frame.hz.iter().zip(row) {
            let x = log_x(freq);
            let y = (-(db as f32) * 0.1 / depth).clamp(0., 1.);
            let p = b.origin + point(px(wh * x), px(ht * y));
            if last.is_none() {
                line.move_to(p);
                fill.move_to(point(p.x, b.bottom()));
            } else {
                line.line_to(p);
            }
            fill.line_to(p);
            last = Some(p);
        }
        if let Some(p) = last {
            fill.line_to(point(p.x, b.bottom()));
            fill.close();
            if let Ok(path) = fill.build() {
                w.paint_path(path, rgba(color << 8 | 0x48));
            }
            if let Ok(path) = line.build() {
                w.paint_path(path, rgb(*color));
            }
        }
    }
}

impl Graph {
    fn with_live(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Live)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                edit(v);
                cx.notify();
            }
        });
    }
    fn button(
        ui: Chrome,
        cx: &Context<Self>,
        name: impl Into<SharedString>,
        active: bool,
        action: impl Fn(&mut Live) + 'static,
    ) -> Div {
        ui.control(name, active).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, _, _, cx| {
                cx.stop_propagation();
                v.with_live(cx, &action)
            }),
        )
    }
    fn dropdown(&self, ui: Chrome, cx: &Context<Self>, warp: bool, current: usize) -> Div {
        let options = if warp { &WARP[..] } else { &SPEED[..] };
        let expanded = self.menu == Some(warp);
        let mut button = ui
            .control(format!("{}  ▾", crate::tr(options[current].1)), expanded)
            .relative()
            .text_left()
            .w(px(if warp { 86. } else { 98. }))
            .h(px(20.))
            .line_height(px(18.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.menu = (!expanded).then_some(warp);
                    cx.notify();
                }),
            );
        if expanded {
            let mut list = stack()
                .absolute()
                .bottom(px(21.))
                .left_0()
                .w(px(112.))
                .bg(rgb(ui.panel))
                .border_1()
                .border_color(rgb(ui.edge))
                .shadow_lg()
                .occlude();
            for (i, &(_, label_text)) in options.iter().enumerate() {
                let label_text = crate::tr(label_text);
                list = list.child(
                    label(
                        format!("{} {label_text}", if current == i { "✓" } else { "   " }),
                        ui.text,
                    )
                    .h(px(21.))
                    .line_height(px(21.))
                    .w_full()
                    .px_1()
                    .hover(move |b| b.bg(rgb(ui.hot())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.menu = None;
                            v.with_live(cx, |v| {
                                if warp {
                                    v.rta.plan.warp = i;
                                } else {
                                    v.rta.plan.speed = i;
                                }
                                v.rta.pause = false;
                            });
                        }),
                    ),
                );
            }
            button = button.child(list);
        }
        button
    }
    fn contents(&self, cx: &Context<Self>, v: &Live, s: &State, w: &Window) -> Div {
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        let depth = self.depth;
        let rta = &v.rta;
        let shown = rta.frame.as_ref();
        let mut lines = vec![];
        let mut legend = stack()
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .bg(rgba(0x080808d5))
            .border_1()
            .rounded(px(4.))
            .border_color(rgb(0x494949))
            .p_1()
            .w(px(112.));
        let mut title = crate::tr("Анализатор в реальном времени").to_owned();
        if let Some(x) = self.hover {
            let hz = hz_at(x);
            title = crate::i18n::message("{hz:.0} Гц", &[format_args!("{hz:.0}")]);
            if let Some(db) = shown.and_then(|f| peak_at(f, x)) {
                title.push_str(&crate::i18n::message(
                    "    {db:.1} дБ",
                    &[format_args!("{db:.1}")],
                ));
            }
        }
        for r in s.music.console.iter().filter(|r| r.master).chain(
            rta.plan
                .routes
                .iter()
                .filter_map(|id| s.music.console.iter().find(|r| r.id == *id)),
        ) {
            let color = if r.master {
                0xeeeeee
            } else {
                Live::route_tint(s, r)
            };
            let id = r.id.clone();
            lines.push((id.clone(), color));
            legend = legend.child(
                label(r.name.clone(), color)
                    .w_full()
                    .truncate()
                    .line_height(px(15.))
                    .h(px(15.))
                    .when(!r.master, |b| {
                        b.cursor_pointer().hover(|b| b.bg(rgb(BAR))).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                v.with_live(cx, |v| {
                                    v.rta.plan.routes.retain(|route| *route != id);
                                    v.rta.pause = false;
                                })
                            }),
                        )
                    }),
            );
        }
        let mut grid = div()
            .flex_1()
            .relative()
            .mx(px(MARGIN))
            .mt(px(10.))
            .mb(px(25.))
            .bg(rgb(0x101010))
            .id("spectrum-grid")
            .on_hover(cx.listener(|v, inside: &bool, _, cx| {
                if !inside && v.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, w, cx| {
                v.hover = Some(
                    ((f32::from(e.position.x) - MARGIN)
                        / (f32::from(w.viewport_size().width) - 2. * MARGIN))
                        .clamp(0., 1.),
                );
                cx.notify();
            }))
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                let d = f32::from(e.delta.pixel_delta(px(28.)).y);
                if d.abs() > 0. {
                    v.depth = (v.depth - 12. * d.signum()).clamp(24., 120.);
                    cx.notify();
                }
            }));
        for (i, (hz, name)) in [
            (20., "20"),
            (40., "40"),
            (80., "80"),
            (160., "160"),
            (315., "315"),
            (630., "630"),
            (1250., "1K25"),
            (2500., "2K5"),
            (5000., "5K"),
            (10000., "10K"),
            (20000., "20K"),
        ]
        .iter()
        .enumerate()
        {
            let x = relative(log_x(*hz));
            grid = grid.child(
                div()
                    .absolute()
                    .left(x)
                    .h_full()
                    .w(px(0.65))
                    .bg(rgb(0x363636)),
            );
            if width > 460. || i % 2 == 0 {
                grid = grid.child(
                    label(*name, MUTED)
                        .absolute()
                        .left(x)
                        .ml(px(-17.))
                        .w(px(34.))
                        .text_center()
                        .bottom(px(-21.)),
                );
            }
        }
        let step = if height < 300. && depth > 72. { 24 } else { 12 };
        for db in (0..=depth as usize).step_by(step) {
            let y = relative(db as f32 / depth);
            grid = grid.child(
                div()
                    .absolute()
                    .top(y)
                    .h(px(0.6))
                    .w_full()
                    .bg(rgb(0x353535)),
            );
            for right in [false, true] {
                grid = grid.child(
                    label(format!("{}", -(db as i32)), MUTED)
                        .absolute()
                        .top(y)
                        .mt(px(-7.))
                        .w(px(29.))
                        .text_center()
                        .when(right, |b| b.right(px(-29.)))
                        .when(!right, |b| b.left(px(-29.))),
                );
            }
        }
        if let Some(frame) = rta.frame.clone() {
            grid = grid.child(
                div().absolute().inset_0().overflow_hidden().child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| plot(&frame, &lines, depth, b, w),
                    )
                    .size_full(),
                ),
            );
        } else {
            grid = grid.child(
                label(
                    if rta.error {
                        crate::tr("Проверьте полосы · до 16 каналов")
                    } else {
                        crate::tr("Ожидание данных…")
                    },
                    MUTED,
                )
                .absolute()
                .top(relative(0.55))
                .w_full()
                .text_center(),
            );
        }
        if let Some(x) = self.hover {
            grid = grid.child(
                div()
                    .absolute()
                    .left(relative(x))
                    .w(px(0.6))
                    .h_full()
                    .bg(rgb(0x989898)),
            );
        }
        let tr = &s.snap.session.transport;
        let ui = Chrome::from_live(v);
        let head = ui
            .bar(23.)
            .child(Self::button(
                ui,
                cx,
                if tr.rolling { "■" } else { "▶" },
                tr.rolling,
                Live::toggle,
            ))
            .child(ui.title(title))
            .child(
                label(
                    crate::i18n::message("{}   дБ", &[format_args!("{}", -(depth as i32))]),
                    ui.sub,
                )
                .pr_2(),
            )
            .child(ui.dismiss().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.with_live(cx, |v| v.rta.panel.visible = false)),
            ));
        let controls = pack()
            .h(px(26.))
            .w_full()
            .bg(rgb(ui.panel))
            .px_1()
            .gap(px(4.))
            .when(width >= 558., |b| {
                b.child(label(crate::tr("Скорость"), ui.text))
            })
            .child(self.dropdown(ui, cx, false, rta.plan.speed))
            .when(width >= 558., |b| {
                b.child(label(crate::tr("Деформация"), ui.text))
            })
            .child(self.dropdown(ui, cx, true, rta.plan.warp))
            .child(div().flex_1())
            .child(Self::button(
                ui,
                cx,
                crate::tr("Очистить"),
                false,
                |v| {
                    v.rta.plan.routes.clear();
                    v.rta.pause = false;
                },
            ))
            .child(Self::button(
                ui,
                cx,
                crate::tr("Заморозить"),
                rta.pause,
                |v| {
                    if v.rta.frame.is_some() {
                        v.rta.pause = !v.rta.pause;
                    }
                },
            ))
            .child(
                label("◢", ui.sub)
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(MouseButton::Left, |_, w, _| {
                        w.start_window_resize(ResizeEdge::BottomRight)
                    }),
            );
        stack()
            .size_full()
            .child(head)
            .child(grid.child(legend))
            .when(self.menu.is_some(), |b| {
                b.child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, _, _, cx| {
                        v.menu = None;
                        cx.notify();
                    }),
                ))
            })
            .child(controls)
    }
}
impl Render for Graph {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(0x101010))
            .text_size(px(11.))
            .text_color(rgb(INK))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.is_held {
                    return;
                }
                match k.keystroke.key.as_str() {
                    "escape" if v.menu.is_some() => v.menu = None,
                    "escape" => w.remove_window(),
                    "f" | "а" if k.keystroke.modifiers.alt && k.keystroke.modifiers.shift => {
                        w.remove_window()
                    }
                    "space" => v.with_live(cx, Live::toggle),
                    _ => return,
                }
                cx.notify();
            }));
        if let Some(owner) = self.owner.upgrade() {
            let v = owner.read(cx);
            if let Some(s) = v.state.as_ref() {
                body = body.child(self.contents(cx, v, s, w));
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Analyzer, SpectrumTrace, hz_at, log_x, peak_at};
    fn trace(token: u64) -> SpectrumTrace {
        SpectrumTrace {
            token,
            hz: vec![100., 10000.],
            tenths: [
                ("a".into(), vec![-500, -100]),
                ("b".into(), vec![-200, -600]),
            ]
            .into(),
        }
    }
    #[test]
    fn cursor_interpolates_each_log_segment_before_taking_the_peak() {
        let f = trace(1);
        for (freq, db) in [
            (20., -20.),
            (100., -20.),
            (1000., -30.),
            (10000., -10.),
            (20000., -10.),
        ] {
            let x = log_x(freq);
            assert!((hz_at(x) / freq - 1.).abs() < 1e-5);
            assert!((peak_at(&f, x).unwrap() - db).abs() < 1e-4);
        }
    }
    #[test]
    fn stale_incomplete_and_frozen_packets_do_not_publish() {
        let mut r = Analyzer::default();
        r.toggle();
        assert!(!r.receive(Box::new(trace(1))));
        let mut bad = trace(0);
        bad.hz.pop();
        assert!(!r.receive(Box::new(bad)));
        assert!(r.receive(Box::new(trace(0))));
        r.pause = true;
        assert!(!r.receive(Box::new(trace(0))));
        assert_eq!(r.data().unwrap()["seq"], 1);
        r.toggle();
        assert!(r.data().is_err());
    }
}
