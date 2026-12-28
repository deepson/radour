// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Selection report. Graph shapes and colour scale adapted from
//! Robin Gareus, Copyright (C) 2016-2021, Ardour 9.8 (GPL-2.0-or-later).
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/export_analysis_graphs.cc#L76-L132
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/export_analysis_graphs.cc#L267-L279
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/export_analysis_graphs.cc#L385-L450
use super::*;
use auxiliary::Chrome;
use daw_control::engine::Loudness;
use serde::Deserialize;
use std::sync::mpsc::{self, Receiver};

mod comparison;

const WIDTH: usize = 800;
const HEIGHT: usize = 200;
#[derive(Deserialize)]
struct Source {
    name: String,
    track: String,
    region: String,
    start: u64,
    end: u64,
    analyzed: u64,
    #[serde(default)]
    integrated_source: Option<String>,
    #[serde(default)]
    true_peak_source: Option<String>,
    #[serde(default)]
    range_source: Option<String>,
    peaks: Vec<Vec<[f32; 2]>>,
    overs: Vec<Vec<usize>>,
    histogram: Vec<u32>,
    freq_y: [usize; 6],
    spectrum_hex: String,
    #[serde(flatten)]
    levels: Loudness,
}

#[derive(Deserialize)]
struct Report {
    revision: u64,
    rate: u32,
    rows: Vec<Source>,
}
impl Report {
    fn decode(mut v: Value) -> Result<Self, String> {
        for row in v["rows"].as_array_mut().ok_or(crate::tr("Нет измерений"))? {
            // No master output gain applies to a playlist read.
            if !row.is_object() {
                return Err(crate::tr("Нет данных источника").into());
            }
            row["output_db"] = json!(0.);
        }
        let report: Self =
            serde_json::from_value(v).map_err(|_| crate::tr("Неполный ответ анализатора"))?;
        if !(1..=8).contains(&report.rows.len())
            || report.rate == 0
            || report.rows.iter().any(|r| {
                r.end <= r.start
                    || r.analyzed != r.end - r.start
                    || !(1..=2).contains(&r.peaks.len())
                    || r.peaks.len() != r.overs.len()
                    || r.peaks.iter().any(|p| p.len() != WIDTH)
                    || !(r.histogram.is_empty() || r.histogram.len() == 540)
                    || r.spectrum_hex.len() != 2 * WIDTH * HEIGHT
                    || !r.spectrum_hex.bytes().all(|b| b.is_ascii_hexdigit())
                    || r.freq_y.iter().any(|y| *y > HEIGHT)
            })
        {
            return Err(crate::tr("Не удалось измерить всё выделение").into());
        }
        Ok(report)
    }
}

#[derive(Default)]
pub(super) struct Measurements {
    panel: auxiliary::Panel<WindowReport>,
    request: Option<Receiver<Result<Value, String>>>,
    report: Option<Report>,
    error: Option<String>,
    fps: Option<[u32; 2]>,
    generation: u64,
    tab: usize,
    log: bool,
    rect: bool,
}
impl Measurements {
    pub fn status(&self, revision: u64) -> Value {
        let mut o = self.panel.status();
        o["busy"] = json!(self.busy());
        o["error"] = json!(self.error);
        o["generation"] = json!(self.generation);
        o["tab"] = json!(self.tab);
        o["logarithmic"] = json!(self.log);
        o["rectified"] = json!(self.rect);
        o["comparison"] = self
            .comparison(revision)
            .map_or(Value::Null, |v| v.status());
        if let Some(r) = &self.report {
            o["stale"] = json!(r.revision != revision);
            o["rows"]=json!(r.rows.iter().map(|t|json!({"track":t.track,"region":t.region,"start":t.start,"end":t.end,"name":t.name,"levels":t.levels,"integrated_source":t.integrated_source,"true_peak_source":t.true_peak_source,"range_source":t.range_source,"channels":t.peaks.len(),"checks":export::checks(&t.levels)})).collect::<Vec<_>>());
        }
        o
    }
    pub fn busy(&self) -> bool {
        self.request.is_some()
    }
    pub fn sync(&mut self, cx: &mut Context<Live>, s: Option<&State>, closing: bool) {
        self.panel.sync(cx, s, closing);
        if closing || !self.panel.visible {
            self.request = None;
            self.report = None;
            self.error = None;
            self.fps = None;
            return;
        }
        self.fps = s.and_then(|s| comparison::film_rate(s.film.as_deref()?, s.model.rate));
        if let Some(rx) = &self.request {
            let reply = match rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(crate::tr("Движок не ответил").into()),
            };
            self.request = None;
            match reply.and_then(Report::decode) {
                Ok(r) => {
                    self.generation = self.generation.wrapping_add(1);
                    self.tab = self.tab.min(r.rows.len() - 1);
                    self.report = Some(r);
                }
                Err(e) => self.error = Some(e),
            }
            cx.notify();
        }
    }
    fn cycle(&mut self, back: bool) {
        if let Some(r) = &self.report {
            let n = r.rows.len();
            self.tab = (self.tab + if back { n - 1 } else { 1 }) % n;
        }
    }
}
impl Live {
    pub(super) fn configure_measurements(&mut self, a: &Value) -> Result<(), String> {
        let visible = a["visible"].as_bool().ok_or(crate::tr("Видимость"))?;
        let refresh = a["refresh"]
            .as_bool()
            .ok_or(crate::tr("Повтор измерения"))?;
        let tab = a["tab"]
            .as_u64()
            .filter(|i| *i < 8)
            .ok_or(crate::tr("Номер вкладки"))? as usize;
        if !visible && refresh {
            return Err(crate::tr("Сначала откройте отчёт").into());
        }
        if visible && (refresh || (self.measurements.report.is_none() && !self.measurements.busy()))
        {
            let mut query = self.analysis_query(true)?;
            let n = query["regions"].as_array().unwrap().len().max(
                query["ranges"].as_array().unwrap().len()
                    * query["tracks"].as_array().unwrap().len(),
            );
            if tab >= n {
                return Err(crate::tr("Нет такой вкладки").into());
            }
            query["graphs"] = json!(true);
            let (tx, rx) = mpsc::channel();
            self.tx
                .try_send(Action::Remote(("clip.loudness".into(), query, tx)))
                .map_err(|_| crate::tr("Движок занят"))?;
            self.measurements.request = Some(rx);
            self.measurements.report = None;
            self.measurements.error = None;
        } else if visible
            && self
                .measurements
                .report
                .as_ref()
                .is_some_and(|r| tab >= r.rows.len())
        {
            return Err(crate::tr("Нет такой вкладки").into());
        }
        let m = &mut self.measurements;
        m.panel.visible = visible;
        m.log = a["logarithmic"] == true;
        m.rect = a["rectified"] == true;
        m.tab = tab;
        Ok(())
    }
    pub(super) fn open_measurements(&mut self) {
        if let Err(e)=self.configure_measurements(&json!({"visible":true,"refresh":true,"tab":0,"logarithmic":self.measurements.log,"rectified":self.measurements.rect})){self.status=e;}
    }
}

fn display(value: Option<f32>, unit: &str) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.1} {unit}"))
}
fn color(v: f32) -> [u8; 4] {
    let h = (252. - 260. * v).rem_euclid(360.) / 60.;
    let c = 0.9 * v.sqrt();
    let m = v.sqrt() - c;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let to = |z: f32| ((z + m) * 255.).round() as u8;
    [to(b), to(g), to(r), 255]
}
fn raster(t: &Source) -> Arc<RenderImage> {
    let mut image = ::image::RgbaImage::new(WIDTH as u32, HEIGHT as u32);
    let palette: [_; 256] = std::array::from_fn(|i| ::image::Rgba(color(i as f32 / 255.)));
    for (p, bytes) in image
        .pixels_mut()
        .zip(t.spectrum_hex.as_bytes().as_chunks::<2>().0)
    {
        let digit = |b: u8| (b as char).to_digit(16).unwrap_or_default() as usize;
        *p = palette[(digit(bytes[0]) << 4) + digit(bytes[1])];
    }
    Arc::new(RenderImage::new([::image::Frame::new(image)]))
}

fn amplitude(v: f32, log: bool) -> f32 {
    let v = v.clamp(-1., 1.);
    if log && v != 0. {
        v.signum() * (1. + 20. * v.abs().log10() / 192.).max(0.).powi(8)
    } else {
        v
    }
}
fn wave(t: &Source, log: bool, rect: bool) -> Arc<RenderImage> {
    let h = if t.peaks.len() == 1 { 240 } else { 144 };
    let mut image = ::image::RgbaImage::from_pixel(
        WIDTH as u32,
        h * t.peaks.len() as u32,
        ::image::Rgba([0, 0, 0, 255]),
    );
    for (c, data) in t.peaks.iter().enumerate() {
        let base = c as u32 * h;
        let y = |v: f32| {
            base + (((h - 2) as f32 * if rect { 1. - v.abs() } else { 0.5 - 0.5 * v }).round()
                as u32)
                .min(h - 2)
        };
        for (x, &[a, b]) in data.iter().enumerate() {
            let over = t.overs[c].binary_search(&x).is_ok();
            let a = amplitude(a, log);
            let b = amplitude(b, log);
            let (top, bot) = if rect {
                (y(b.abs().max(a.abs())), y(0.))
            } else {
                (y(b), y(a))
            };
            for row in top..=bot {
                image.put_pixel(
                    x as u32,
                    row,
                    ::image::Rgba(if over {
                        [71, 84, 255, 255]
                    } else {
                        [192, 192, 192, 255]
                    }),
                );
            }
        }
    }
    Arc::new(RenderImage::new([::image::Frame::new(image)]))
}
fn plot(image: Arc<RenderImage>) -> Div {
    div().relative().flex_1().h_full().bg(rgb(BLACK)).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let _ = w.paint_image(b, b, Default::default(), image, 0, false);
            },
        )
        .absolute()
        .size_full(),
    )
}
fn histogram(t: &Source) -> Div {
    let mut chart = div()
        .flex_1()
        .h_full()
        .bg(rgb(BLACK))
        .relative()
        .overflow_hidden();
    let max = t.histogram.iter().copied().max().unwrap_or_default();
    if max == 0 {
        return chart
            .flex()
            .items_center()
            .justify_center()
            .child(label(crate::tr("Нет кратковременных замеров"), MUTED));
    }
    for i in (0..=45).step_by(5) {
        let x = (i as f32 + 6.) / 54.;
        let [b, g, r, _] = color(x);
        let shade = u32::from_be_bytes([0, r / 2, g / 2, b / 2]);
        chart = chart
            .child(
                div()
                    .absolute()
                    .left(relative(x))
                    .h_full()
                    .w(px(1.))
                    .bg(rgb(0x303030)),
            )
            .child(
                label(format!("{}", i - 53), INK)
                    .absolute()
                    .top_0()
                    .left(relative(x))
                    .ml(px(-10.))
                    .w(px(21.))
                    .text_center()
                    .bg(rgb(shade)),
            );
    }
    for (i, &n) in t.histogram.iter().enumerate() {
        if n > 0 {
            chart = chart.child(
                div()
                    .absolute()
                    .left(relative(i as f32 / 540.))
                    .bottom_0()
                    .h(relative(0.82 * n as f32 / max as f32))
                    .w(px(1.))
                    .bg(rgb(0xb4b4b4)),
            );
        }
    }
    chart.child(label("LUFS-S", MUTED).absolute().left(px(3.)).bottom_0())
}
fn readout(ui: Chrome, a: &str, x: String, b: &str, y: String) -> Div {
    stack()
        .h_full()
        .bg(rgb(ui.base))
        .w(relative(0.25))
        .justify_center()
        .items_center()
        .child(label(a, ui.sub))
        .child(label(x, ui.text).text_size(px(19.)).line_height(px(28.)))
        .child(label(b, ui.sub).mt(px(6.)))
        .child(label(y, ui.text).text_size(px(19.)).line_height(px(28.)))
}
fn checks(ui: Chrome, t: &Source) -> Div {
    let mut grid = pack()
        .w_full()
        .h(px(76.))
        .flex_none()
        .bg(rgb(ui.base))
        .px_2();
    let list = export::checks(&t.levels);
    for group in list.chunks(4) {
        let mut col = stack().h_full().flex_1().py_1();
        for &(name, level) in group {
            let (word, color) = match level {
                Some(0) => ("✓", ui.mint()),
                Some(-1) => (crate::tr("↓ тише"), ui.accent),
                Some(_) => (crate::tr("↑ выше"), ui.alert()),
                None => ("—", ui.sub),
            };
            col = col.child(
                pack()
                    .w_full()
                    .h(px(17.))
                    .child(label(name, ui.text).truncate().flex_1())
                    .child(label(word, color).mr(px(14.))),
            );
        }
        grid = grid.child(col);
    }
    grid
}

struct Pictures {
    generation: u64,
    tab: usize,
    log: bool,
    rect: bool,
    spec: Arc<RenderImage>,
    wave: Arc<RenderImage>,
}
struct WindowReport {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    cache: Option<Pictures>,
}
impl auxiliary::Companion for WindowReport {
    const TITLE: &'static str = "Radour · Анализ громкости";
    const MIN: (f32, f32) = (550., 466.);
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.measurements.panel
    }
    fn initial(_: &State) -> (f32, f32) {
        (704., 572.)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            cache: None,
        }
    }
}
impl WindowReport {
    fn with_live(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Live)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                action(v);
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
                v.with_live(cx, &action);
            }),
        )
    }
    fn contents(&mut self, cx: &Context<Self>, v: &Live, s: &State, w: &mut Window) -> Div {
        let m = &v.measurements;
        let mut title = crate::tr("Анализ громкости").to_owned();
        if let Some(r) = &m.report {
            if r.revision != s.snap.version.revision {
                title.push_str(crate::tr("   ·   Сессия изменилась"));
            }
            let row = &r.rows[m.tab];
            title.push_str(&crate::i18n::message(
                "     ·     {}     ·     {:.3} с",
                &[
                    format_args!("{}", row.name),
                    format_args!("{:.3}", (row.end - row.start) as f64 / r.rate as f64),
                ],
            ));
        }
        let close = |v: &mut Live| v.measurements.panel.visible = false;
        let ui = Chrome::from_live(v);
        let header = ui
            .bar(25.)
            .child(ui.title(title))
            .child(ui.dismiss().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| v.with_live(cx, close)),
            ));
        let mut root = stack().size_full().child(header);
        let mut bottom = pack().h(px(27.)).w_full().flex_none().px_1().pr(px(19.));
        if let Some(r) = &m.report {
            let mut tabs = pack().h(px(24.)).w_full().flex_none();
            let pair = m.comparison(s.snap.version.revision);
            for (i, t) in r.rows.iter().enumerate() {
                let caption = if pair.is_some() {
                    format!("{}  {}", if i == 0 { "A" } else { "B" }, t.name)
                } else {
                    format!("{}  {}", i + 1, t.name)
                };
                tabs = tabs.child(
                    Self::button(ui, cx, caption, i == m.tab, move |v| {
                        if v.measurements
                            .report
                            .as_ref()
                            .is_some_and(|r| i < r.rows.len())
                        {
                            v.measurements.tab = i;
                        }
                    })
                    .flex_1()
                    .min_w_0()
                    .truncate(),
                );
            }
            root = root.child(tabs);
            if let Some(pair) = pair {
                root = root.child(pair.view(ui, m.tab));
            }
            let t = &r.rows[m.tab];
            let levels = &t.levels;
            root = root.child(
                pack()
                    .w_full()
                    .h(px(114.))
                    .flex_none()
                    .child(readout(
                        ui,
                        crate::tr("Пиковое значение"),
                        display(levels.sample_dbfs, "dBFS"),
                        if t.true_peak_source.as_deref() == Some("radour") {
                            crate::tr("Истинный пик · Radour")
                        } else {
                            crate::tr("Истинный пик")
                        },
                        display(levels.true_dbtp, "dBTP"),
                    ))
                    .child(histogram(t))
                    .child(readout(
                        ui,
                        if t.integrated_source.as_deref() == Some("radour") {
                            "LUFS-I · Radour"
                        } else {
                            crate::tr("Средняя громкость")
                        },
                        display(levels.integrated_lufs, "LUFS"),
                        if t.range_source.as_deref() == Some("radour") {
                            "LRA · Radour"
                        } else {
                            crate::tr("Диапазон громкости")
                        },
                        display(levels.range_lu, "LU"),
                    )),
            );
            if self.cache.as_ref().is_some_and(|p| {
                p.generation != m.generation || p.tab != m.tab || p.log != m.log || p.rect != m.rect
            }) && let Some(p) = self.cache.take()
            {
                let _ = w.drop_image(p.wave);
                let _ = w.drop_image(p.spec);
            }
            let p = self.cache.get_or_insert_with(|| Pictures {
                generation: m.generation,
                tab: m.tab,
                log: m.log,
                rect: m.rect,
                spec: raster(t),
                wave: wave(t, m.log, m.rect),
            });
            let mut trace = plot(p.wave.clone());
            let mut spec = plot(p.spec.clone());
            let n = t.peaks.len() as f32;
            for c in 0..t.peaks.len() {
                for level in if m.log {
                    &[-3, -9, -18][..]
                } else {
                    &[-3, -9][..]
                } {
                    let db = amplitude(10f32.powf(*level as f32 / 20.), m.log);
                    let y = (c as f32 + if m.rect { 1. - db } else { (1. - db) * 0.5 }) / n;
                    trace = grid_line(ui, trace, y, &level.to_string());
                    if !m.rect {
                        trace =
                            grid_line(ui, trace, (2. * c as f32 + 1.) / n - y, &level.to_string());
                    }
                }
            }
            for (i, name) in ["100", "500", "1k", "5k", "10k"].iter().enumerate() {
                spec = grid_line(ui, spec, t.freq_y[i + 1] as f32 / HEIGHT as f32, name);
            }
            let mut legend = div().w(px(44.)).h_full().relative();
            for i in 0..60 {
                let [b, g, r, _] = color(1. - i as f32 / 60.);
                let shade = u32::from_be_bytes([0, r, g, b]);
                legend = legend.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(relative(i as f32 / 60.))
                        .w(px(6.))
                        .h(relative(0.019))
                        .bg(rgb(shade)),
                );
            }
            for (i, x) in ["0", "−30", "−60", "−90", "−120"].iter().enumerate() {
                legend = legend.child(
                    label(*x, ui.sub)
                        .absolute()
                        .left(px(10.))
                        .top(relative(i as f32 / 4.))
                        .mt(px(-3. * i as f32)),
                );
            }
            let row = |name: &str| {
                pack()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .my(px(1.))
                    .child(label(name.to_owned(), ui.sub).w(px(53.)).pl_1())
            };
            root = root
                .child(
                    row("dBFS").child(trace).child(
                        stack()
                            .w(px(44.))
                            .gap(px(2.))
                            .child(Self::button(ui, cx, "Log", m.log, |v| {
                                v.measurements.log ^= true
                            }))
                            .child(Self::button(ui, cx, "Rect", m.rect, |v| {
                                v.measurements.rect ^= true
                            })),
                    ),
                )
                .child(row(crate::tr("Гц")).child(spec).child(legend))
                .child(checks(ui, t));
            bottom = bottom.child(
                label(
                    crate::i18n::message(
                        "Макс. S / M     {}  /  {}",
                        &[
                            format_args!("{}", display(levels.short_lufs, "LUFS")),
                            format_args!("{}", display(levels.momentary_lufs, "LUFS")),
                        ],
                    ),
                    ui.text,
                )
                .truncate()
                .flex_1(),
            );
        } else {
            root = root.child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(label(
                        m.error
                            .clone()
                            .unwrap_or_else(|| crate::tr("Измеряю выделение…").to_owned()),
                        if m.error.is_some() {
                            ui.alert()
                        } else {
                            ui.text
                        },
                    )),
            );
            bottom = bottom.child(div().flex_1());
        }
        if v.analysis_query(true).is_ok() {
            bottom = bottom.child(Self::button(
                ui,
                cx,
                crate::tr("Повторить   F5"),
                false,
                Live::open_measurements,
            ));
        }
        root.child(bottom.child(Self::button(ui, cx, crate::tr("Закрыть"), false, close)))
            .child(
                label("◢", ui.sub)
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(MouseButton::Left, |_, w, _| {
                        w.start_window_resize(ResizeEdge::BottomRight)
                    }),
            )
    }
}
fn grid_line(ui: Chrome, panel: Div, y: f32, text: &str) -> Div {
    panel
        .child(
            div()
                .absolute()
                .top(relative(y))
                .h(px(1.))
                .w_full()
                .bg(rgba(0xbbbbbb30)),
        )
        .child(
            label(text.to_owned(), ui.sub)
                .absolute()
                .top(relative(y))
                .left(px(-30.))
                .mt(px(-7.))
                .w(px(27.))
                .text_right(),
        )
}
impl Render for WindowReport {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(BAR))
            .text_size(px(11.))
            .text_color(rgb(INK))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.is_held {
                    return;
                }
                let key = k.keystroke.key.as_str();
                match key {
                    "escape" => w.remove_window(),
                    "f5" => v.with_live(cx, Live::open_measurements),
                    "left" | "right" | "tab" => v.with_live(cx, |v| {
                        v.measurements
                            .cycle(key == "left" || k.keystroke.modifiers.shift)
                    }),
                    "l" => v.with_live(cx, |v| v.measurements.log ^= true),
                    "r" => v.with_live(cx, |v| v.measurements.rect ^= true),
                    _ => return,
                }
                cx.notify();
            }));
        if let Some(owner) = self.owner.upgrade() {
            let v = owner.read(cx);
            if let Some(s) = v.state.as_ref() {
                let ui = Chrome::from_live(v);
                body = body
                    .bg(rgb(ui.panel))
                    .text_color(rgb(ui.text))
                    .child(self.contents(cx, v, s, w));
            }
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use super::{Report, amplitude, color, json};
    #[test]
    fn scale_preserves_polarity_silence_and_clipping() {
        for log in [false, true] {
            assert_eq!(amplitude(0., log), 0.);
            assert_eq!(amplitude(1.25, log), 1.);
            assert_eq!(amplitude(-0.2, log), -amplitude(0.2, log));
        }
        assert!(amplitude(0.01, true) > 0.01);
        assert_eq!(color(0.), [0, 0, 0, 255]);
        assert!(color(1.)[2] > 240);
    }
    #[test]
    fn invalid_rows_never_reach_the_renderer() {
        for rows in [json!([]), json!([null]), json!([{"name":"a"}])] {
            assert!(Report::decode(json!({"rate":48000,"revision":0,"rows":rows})).is_err());
        }
    }
}
