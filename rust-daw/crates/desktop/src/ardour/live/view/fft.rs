// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-03. AnalysisWindow for selected ranges or regions.
//! Derived from Ardour 9.8, copyright David Robillard, Paul Davis,
//! Sampo Savolainen, Doug McLain, Carl Hetherington and Robin Gareus.
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/fft_graph.cc#L443-L662
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/fft_result.cc#L80-L119
use super::*;
use auxiliary::Chrome;
use serde::Deserialize;
use std::sync::mpsc::{self, Receiver};

#[derive(Deserialize)]
struct Trace {
    track: String,
    region: String,
    name: String,
    windows: u32,
    min: Vec<i16>,
    mean: Vec<i16>,
    max: Vec<i16>,
}
#[derive(Deserialize)]
struct Report {
    revision: u64,
    rate: u32,
    size: usize,
    rows: Vec<Trace>,
}
impl Report {
    fn decode(value: Value) -> Result<Self, String> {
        let r: Self =
            serde_json::from_value(value).map_err(|_| crate::tr("Не удалось прочитать спектр"))?;
        if r.size != 16384
            || r.rate == 0
            || !(1..=8).contains(&r.rows.len())
            || r.rows.iter().any(|t| {
                t.windows == 0 || [&t.min, &t.max, &t.mean].iter().any(|v| v.len() != 8191)
            })
        {
            return Err(crate::tr("Неполные данные спектра").into());
        }
        Ok(r)
    }
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Options {
    pink: bool,
    bands: bool,
    fit: bool,
    hidden: u8,
}
#[derive(Default)]
pub(super) struct Comparison {
    panel: auxiliary::Panel<Graph>,
    request: Option<Receiver<Result<Value, String>>>,
    report: Option<Arc<Report>>,
    problem: Option<String>,
    options: Options,
    generation: u64,
}
impl Comparison {
    pub fn status(&self, revision: u64) -> Value {
        let mut data = self.panel.status();
        let o = self.options;
        data["busy"] = json!(self.request.is_some());
        data["error"] = json!(self.problem);
        data["fit"] = json!(o.fit);
        data["bands"] = json!(o.bands);
        data["pink"] = json!(o.pink);
        data["hidden"] = json!(
            (0..8)
                .filter(|i| o.hidden & (1 << i) != 0)
                .collect::<Vec<_>>()
        );
        data["generation"] = json!(self.generation);
        if let Some(r) = &self.report {
            data["stale"] = json!(revision != r.revision);
            data["rate"] = json!(r.rate);
            data["size"] = json!(r.size);
            data["rows"]=json!(r.rows.iter().map(|t|json!({"track":t.track,"region":t.region,"name":t.name,"windows":t.windows})).collect::<Vec<_>>());
        }
        data
    }
    pub fn sync(&mut self, cx: &mut Context<Live>, s: Option<&State>, closing: bool) {
        self.panel.sync(cx, s, closing);
        if !self.panel.visible || closing {
            self.report = None;
            self.problem = None;
            self.request = None;
            return;
        }
        if let Some(rx) = &self.request {
            let reply = match rx.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(crate::tr("Нет ответа движка").into()),
            };
            self.request = None;
            match reply.and_then(Report::decode) {
                Ok(result) => {
                    self.generation = self.generation.wrapping_add(1);
                    self.options.hidden &= ((1u16 << result.rows.len()) - 1) as u8;
                    self.report = Some(Arc::new(result));
                }
                Err(message) => self.problem = Some(message),
            }
            cx.notify();
        }
    }
}
impl Live {
    pub(super) fn analysis_query(&self, loudness: bool) -> Result<Value, String> {
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        if self.waiting
            || s.punch.is_some()
            || !s.snap.session.transport.stopped
            || s.snap.session.transport.exporting()
        {
            return Err(crate::tr("Остановите транспорт для анализа").into());
        }
        if self.fft.request.is_some() || self.measurements.busy() {
            return Err(crate::tr("Подождите окончания анализа").into());
        }
        let ranges = self.edit.spans();
        if self.edit.is_automation() {
            return Err(
                crate::tr("Выберите звуковую область или выделите время на дорожке").into(),
            );
        }
        let (tracks, regions) = if !ranges.is_empty() {
            (self.audio_lanes(), vec![])
        } else {
            self.region_address()
                .ok_or(crate::tr("Выберите области или диапазоны"))?
        };
        if !(1..=8).contains(&tracks.len()) || regions.len() > 8 || ranges.len() > 32 {
            return Err(crate::tr("Выберите до восьми звуковых дорожек или областей").into());
        }
        if loudness && ranges.len() * tracks.len() > 8 {
            return Err(crate::tr("Выберите не более 8 сочетаний дорожек и диапазонов").into());
        }
        Ok(json!({"tracks":tracks,"regions":regions,"ranges":ranges}))
    }
    pub(super) fn can_compare(&self) -> bool {
        self.analysis_query(false).is_ok()
    }
    fn request_fft(&mut self) -> Result<(), String> {
        let query = self.analysis_query(false)?;
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(Action::Remote(("clip.spectrum".into(), query, tx)))
            .map_err(|_| crate::tr("Движок занят"))?;
        self.fft.request = Some(rx);
        self.fft.panel.visible = true;
        self.fft.problem = None;
        self.fft.options.hidden = 0;
        Ok(())
    }
    pub(super) fn open_compare(&mut self) {
        if let Err(message) = self.request_fft() {
            self.status = message;
        }
    }
    pub(super) fn configure_compare(&mut self, args: &Value) -> Result<(), String> {
        let visible = args["visible"].as_bool().ok_or(crate::tr("Видимость"))?;
        let refresh = args["refresh"].as_bool().ok_or(crate::tr("Обновить"))?;
        if !visible && refresh {
            return Err(crate::tr("Сначала откройте анализатор").into());
        }
        let mut hidden = 0u8;
        for n in args["hidden"]
            .as_array()
            .ok_or(crate::tr("Скрытые строки"))?
        {
            let i = n
                .as_u64()
                .filter(|i| *i < 8)
                .ok_or(crate::tr("Номер строки"))?;
            hidden |= 1 << i;
        }
        if visible && (refresh || self.fft.report.is_none() && self.fft.request.is_none()) {
            self.request_fft()?;
        }
        self.fft.panel.visible = visible;
        self.fft.options = Options {
            fit: args["fit"] == true,
            bands: args["bands"] == true,
            pink: args["pink"] == true,
            hidden,
        };
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Column {
    x: f32,
    y: f32,
    min: f32,
    max: f32,
}
struct Lines {
    top: f32,
    bottom: f32,
    traces: Vec<(usize, Vec<Column>)>,
}
fn x_at(bin: f32) -> f32 {
    (bin * 0.5).max(1.).log2() / 12.
}
fn db(n: i16, i: usize, pink: bool) -> f32 {
    if pink && n > -2000 {
        n as f32 / 10. + 10. * (i.max(1) as f32 / 63.096).log10()
    } else {
        n as f32 / 10.
    }
}
impl Lines {
    fn gather(r: &Report, width: u32, opts: Options) -> Self {
        let mut traces = Vec::new();
        let mut top = -200f32;
        let mut bottom = f32::INFINITY;
        let pixels = width.max(1) as f32;
        for (index, t) in r.rows.iter().enumerate() {
            if opts.hidden & (1 << index) != 0 {
                continue;
            }
            let mut line: Vec<Column> = Vec::new();
            let (mut lo, mut hi) = (f32::INFINITY, -200f32);
            for (i, &p) in t.mean.iter().enumerate() {
                let x = (x_at(i as f32) * pixels).floor() / pixels;
                let y = db(p, i, opts.pink);
                let min = db(t.min[i], i, opts.pink);
                let max = db(t.max[i], i, opts.pink);
                lo = lo.min(y);
                hi = hi.max(y);
                if let Some(c) = line.last_mut()
                    && c.x == x
                {
                    c.y = c.y.max(y);
                    c.min = c.min.min(min);
                    c.max = c.max.max(max);
                } else {
                    line.push(Column { x, y, min, max });
                }
            }
            if lo < hi {
                top = top.max(hi);
                bottom = bottom.min(lo);
            }
            traces.push((index, line));
        }
        if !opts.fit || top <= bottom {
            top = 0.;
            bottom = -108.;
        } else if top - bottom < 24. {
            top += 6.;
            bottom = top - 24.;
        }
        Self {
            top,
            bottom,
            traces,
        }
    }
    fn paint(&self, b: Bounds<Pixels>, w: &mut Window, colors: [u32; 8], bands: bool) {
        let coord = |x: f32, y: f32| {
            let f = ((self.top - y) / (self.top - self.bottom)).clamp(0., 1.);
            b.origin + point(b.size.width * x, b.size.height * f)
        };
        for (idx, line) in &self.traces {
            let Some(c) = line.first() else { continue };
            let color = colors[*idx];
            if bands {
                let mut fill = PathBuilder::fill();
                fill.move_to(coord(c.x, c.max));
                for p in line.iter().skip(1) {
                    fill.line_to(coord(p.x, p.max));
                }
                for p in line.iter().rev() {
                    fill.line_to(coord(p.x, p.min));
                }
                fill.close();
                if let Ok(path) = fill.build() {
                    w.paint_path(path, rgba(color << 8 | 0x4c));
                }
            }
            let mut path = PathBuilder::stroke(px(0.9));
            path.move_to(coord(c.x, c.y));
            for p in line.iter().skip(1) {
                path.line_to(coord(p.x, p.y));
            }
            if let Ok(path) = path.build() {
                w.paint_path(path, rgb(color));
            }
        }
    }
}
type CacheKey = (u64, u32, Options);
struct Graph {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    cache: Option<(CacheKey, Arc<Lines>)>,
    cursor: Option<f32>,
}
impl auxiliary::Companion for Graph {
    const TITLE: &'static str = "Radour · Спектральный анализ";
    const MIN: (f32, f32) = (508., 295.);
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.fft.panel
    }
    fn initial(_: &State) -> (f32, f32) {
        (782., 368.)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            cache: None,
            cursor: None,
        }
    }
}

const SIDE: f32 = 218.;
const PAD: f32 = 39.;
const RIGHT: f32 = 10.;
impl Graph {
    fn with_live(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Live)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                edit(v);
                cx.notify();
            }
        });
    }
    fn check(
        ui: Chrome,
        cx: &Context<Self>,
        name: impl Into<SharedString>,
        color: u32,
        active: bool,
        action: impl Fn(&mut Live) + 'static,
    ) -> Div {
        pack()
            .px_1()
            .h(px(22.))
            .flex_none()
            .w_full()
            .cursor_pointer()
            .hover(move |b| b.bg(rgb(ui.hot())))
            .child(
                label(
                    if active { "☑" } else { "□" },
                    if active { ui.accent } else { ui.sub },
                )
                .w(px(15.)),
            )
            .child(label(name, color).truncate().flex_1())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| v.with_live(cx, &action)),
            )
    }
    fn contents(&mut self, cx: &Context<Self>, v: &Live, s: &State, w: &Window) -> Div {
        let ui = Chrome::from_live(v);
        let fft = &v.fft;
        let opts = fft.options;
        let width = (f32::from(w.viewport_size().width) - SIDE - PAD - RIGHT).max(1.);
        let mut rows = stack()
            .id("fft-rows")
            .overflow_y_scroll()
            .flex_1()
            .bg(rgb(ui.base));
        let mut colors = [INK; 8];
        let mut graph = div()
            .flex_1()
            .relative()
            .ml(px(PAD))
            .mr(px(RIGHT))
            .my(px(20.))
            .border_1()
            .border_color(rgb(0x999999))
            .id("fft-space")
            .on_hover(cx.listener(|v, inside: &bool, _, cx| {
                if !inside && v.cursor.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, w, cx| {
                let width = f32::from(w.viewport_size().width) - SIDE - PAD - RIGHT;
                v.cursor =
                    Some(((f32::from(e.position.x) - SIDE - PAD) / width.max(1.)).clamp(0., 1.));
                cx.notify();
            }));
        let mut source = crate::tr("Источник сигнала").to_owned();
        let mut title = crate::tr("Спектральный анализ").to_owned();
        if let Some(r) = &fft.report {
            let key = (
                fft.generation,
                (width * w.scale_factor()).round() as u32,
                opts,
            );
            if self.cache.as_ref().is_none_or(|(k, _)| *k != key) {
                self.cache = Some((key, Arc::new(Lines::gather(r, key.1, opts))));
            }
            let lines = self.cache.as_ref().unwrap().1.clone();
            let step = r.rate as f32 / r.size as f32;
            let bins = self
                .cursor
                .map(|x| (2. * (x * 12.).exp2()).round() as usize);
            if let Some(bin) = bins {
                title.push_str(&crate::i18n::message(
                    "     {:.1} Гц",
                    &[format_args!("{:.1}", bin.min(8190) as f32 * step)],
                ));
            }
            source = if r.rows[0].region.is_empty() {
                crate::tr("Выбранные диапазоны")
            } else {
                crate::tr("Выделенные области")
            }
            .into();
            let mut used = HashSet::new();
            for (i, t) in r.rows.iter().enumerate() {
                let route_color = s
                    .music
                    .console
                    .iter()
                    .find(|strip| strip.id == t.track)
                    .map_or(INK, |strip| Live::route_tint(s, strip));
                let color = if used.insert(route_color) {
                    route_color
                } else {
                    [
                        0x85e3b2, 0x6bbbe4, 0xd18cbe, 0x9ca5e5, 0x8cdfeb, 0xe5ca6d, 0xc0e079,
                        0xe68565,
                    ][i]
                };
                colors[i] = color;
                let mut row = Self::check(
                    ui,
                    cx,
                    t.name.clone(),
                    if ui.light() {
                        tint(color, ui.text, 34)
                    } else {
                        color
                    },
                    opts.hidden & (1 << i) == 0,
                    move |v| v.fft.options.hidden ^= 1 << i,
                );
                let readout = if let Some(bin) = bins {
                    let n = bin.min(t.mean.len() - 1);
                    format!("{:.1}", db(t.mean[n], n, opts.pink))
                } else {
                    format!("{}", t.windows)
                };
                row = row.child(label(readout, ui.sub));
                rows = rows.child(row);
            }
            let mut last = -50.;
            for (freq, caption) in [
                (16., "16"),
                (39., "39"),
                (99., "99"),
                (315., "315"),
                (1000., "1K"),
                (3170., "3K17"),
                (10100., "10K1"),
            ] {
                let x = x_at(freq / step);
                if x * width - last < 34. || x > 0.97 {
                    continue;
                }
                last = x * width;
                graph = graph
                    .child(
                        div()
                            .absolute()
                            .left(relative(x))
                            .w(px(0.7))
                            .h_full()
                            .bg(rgb(0x313131)),
                    )
                    .child(
                        label(caption, INK)
                            .absolute()
                            .left(relative(x))
                            .ml(px(-17.))
                            .top(px(-18.))
                            .w(px(34.))
                            .text_center(),
                    );
            }
            let spacing = if lines.top - lines.bottom > 144. {
                24.
            } else {
                12.
            };
            let mut level = ((lines.top + 6.) / spacing).floor() * spacing - 6.;
            while level >= lines.bottom {
                let y = relative((lines.top - level) / (lines.top - lines.bottom));
                graph = graph
                    .child(
                        div()
                            .absolute()
                            .top(y)
                            .h(px(0.7))
                            .w_full()
                            .bg(rgb(0x313131)),
                    )
                    .child(
                        label(format!("{level:.0}"), MUTED)
                            .absolute()
                            .top(y)
                            .mt(px(-7.))
                            .left(px(-37.))
                            .w(px(32.))
                            .text_right(),
                    );
                level -= spacing;
            }
            graph = graph.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| lines.paint(b, w, colors, opts.bands),
                )
                .size_full(),
            );
            if let Some(x) = self.cursor {
                graph = graph.child(
                    div()
                        .absolute()
                        .left(relative(x))
                        .h_full()
                        .w(px(0.7))
                        .bg(rgb(0x989898)),
                );
            }
            graph = graph.child(
                label(
                    if opts.pink {
                        crate::tr("дБ · розовый")
                    } else {
                        "dBFS"
                    },
                    MUTED,
                )
                .absolute()
                .left(px(-34.))
                .bottom(px(-18.)),
            );
            if r.revision != s.snap.version.revision {
                title.push_str(crate::tr("     ·     Сессия изменилась"));
            }
        }
        if fft.request.is_some() {
            title.push_str(crate::tr("     ·     Вычисляю…"));
        }
        if let Some(message) = &fft.problem {
            title = crate::i18n::message("Спектр · {message}", &[format_args!("{message}")]);
        }
        let header = ui
            .bar(24.)
            .child(ui.title(title))
            .child(ui.dismiss().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.with_live(cx, |v| v.fft.panel.visible = false)),
            ));
        let enabled = v.can_compare();
        let sidebar = stack()
            .h_full()
            .w(px(SIDE))
            .flex_none()
            .bg(rgb(ui.panel))
            .child(
                pack()
                    .px_1()
                    .w_full()
                    .h(px(20.))
                    .child(label(crate::tr("Источник"), ui.text).flex_1())
                    .child(label(
                        if self.cursor.is_some() {
                            crate::tr("дБ")
                        } else {
                            crate::tr("Окон")
                        },
                        ui.sub,
                    )),
            )
            .child(rows)
            .child(label(source, ui.sub).text_center().py_1())
            .child(
                ui.control(crate::tr("Повторить анализ"), false)
                    .h(px(24.))
                    .line_height(px(22.))
                    .mx_1()
                    .mb_1()
                    .when(!enabled, |b| b.opacity(0.55).cursor_default())
                    .when(enabled, |b| {
                        b.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| v.with_live(cx, Live::open_compare)),
                        )
                    }),
            )
            .child(Self::check(
                ui,
                cx,
                crate::tr("Уместить диапазон децибелов"),
                ui.text,
                opts.fit,
                |v| v.fft.options.fit ^= true,
            ))
            .child(Self::check(
                ui,
                cx,
                crate::tr("Разброс мощности"),
                ui.text,
                opts.bands,
                |v| v.fft.options.bands ^= true,
            ))
            .child(Self::check(
                ui,
                cx,
                crate::tr("Пропорционально, −18 дБ"),
                ui.text,
                opts.pink,
                |v| v.fft.options.pink ^= true,
            ));
        stack()
            .size_full()
            .child(header)
            .child(div().flex().flex_1().min_h_0().child(sidebar).child(graph))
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
impl Render for Graph {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(0x070707))
            .text_size(px(11.))
            .text_color(rgb(INK))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.is_held {
                    return;
                }
                match k.keystroke.key.as_str() {
                    "escape" => w.remove_window(),
                    "f5" => v.with_live(cx, Live::open_compare),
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
    use super::{Lines, Options, Report, Trace, db, x_at};
    #[test]
    fn overview_preserves_quietest_and_loudest_windows_and_maximum_mean() {
        let mut t = Trace {
            track: "t".into(),
            region: "".into(),
            windows: 2,
            name: "".into(),
            min: vec![-500; 8191],
            mean: vec![-400; 8191],
            max: vec![-350; 8191],
        };
        t.max[8001] = -41;
        t.min[8002] = -1700;
        t.mean[8003] = -210;
        t.max[8003] = -210;
        let r = Report {
            rate: 48000,
            size: 16384,
            revision: 0,
            rows: vec![t],
        };
        let l = Lines::gather(&r, 32, Options::default());
        let last = l.traces[0].1.last().unwrap();
        assert_eq!((last.y, last.min, last.max), (-21., -170., -4.1));
        assert_eq!(l.top, 0.);
        assert_eq!(l.bottom, -108.);
        let fit = Lines::gather(
            &r,
            32,
            Options {
                fit: true,
                ..Default::default()
            },
        );
        assert_eq!((fit.top, fit.bottom), (-15., -39.));
        let none = Lines::gather(
            &r,
            32,
            Options {
                fit: true,
                hidden: 1,
                ..Default::default()
            },
        );
        assert!(none.traces.is_empty());
        assert_eq!(none.bottom, -108.);
    }
    #[test]
    fn flat_pink_and_silence() {
        assert_eq!(db(-2000, 8190, true), -200.);
        assert!((db(-180, 1, true) + 36.).abs() < 0.01);
        assert!((db(-180, 2, true) - db(-180, 1, true) - 3.0103).abs() < 0.001);
        assert_eq!(db(-185, 123, false), -18.5);
        assert_eq!(x_at(2.), 0.);
        assert_eq!(x_at(8192.), 1.);
    }
}
