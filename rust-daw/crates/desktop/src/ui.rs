#[cfg(test)]
mod acceptance;
pub(crate) mod control;
mod input;
pub(crate) mod layout;
pub(crate) mod session;
mod workstation;
use crate::Setup;
use daw_lab_audio::{
    Cache, Rendered,
    device::{Device, Transport},
    media,
};
use daw_lab_core::{Cue, Edit, History, Param, Project};
use gpui::{prelude::*, *};
use input::{Action, Keys, Shortcut};
use layout::{Divider, Layout, Mode};
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::Ordering::{Acquire, Release},
        mpsc,
    },
    time::{Instant, SystemTime},
};
pub(crate) use workstation::resize_edges;

const BASE: u32 = 0x303133;
const PANEL: u32 = 0x3c3c3d;
const BAR: u32 = 0x48494b;
const FAINT: u32 = 0xb0b4b8;
const TEXT: u32 = 0xf3f4f4;
const MINT: u32 = 0x7dce78;
const AMBER: u32 = 0xf9b871;
const LILAC: u32 = 0xc6b0ff;

fn stamp(f: u64, r: u32) -> String {
    let t = f * 1000 / r as u64;
    format!("{:02}:{:02}.{:03}", t / 60000, t / 1000 % 60, t % 1000)
}
fn label(t: impl Into<SharedString>, color: u32, sz: f32) -> Div {
    div()
        .text_size(px(sz))
        .text_color(rgb(color))
        .child(t.into())
}
fn row() -> Div {
    div().flex().flex_row().items_center().gap_2()
}
fn panel() -> Div {
    div()
        .bg(rgb(PANEL))
        .rounded_sm()
        .flex()
        .flex_col()
        .overflow_hidden()
}
#[derive(Clone, Copy)]
enum Gesture {
    Resize(Divider, Point<Pixels>, Layout),
    Fader {
        track: usize,
        y: f32,
        height: f32,
        db: i16,
    },
}

pub struct Editor {
    control: Option<mpsc::Receiver<control::Request>>,
    video: Option<crate::video::Video>,
    samples: Vec<PathBuf>,
    view: layout::Workspace,
    octave: u8,
    track: usize,
    gesture: Option<Gesture>,

    name: String,
    backend: String,
    out: PathBuf,
    p: Project,
    hist: History,
    t: Arc<Transport>,
    device: Option<Device>,
    tick: Instant,
    focus: FocusHandle,
    selected: usize,
    range: Option<Cue>,
    param: Param,
    editing: Option<String>,
    query: String,
    searching: bool,
    visible: Vec<usize>,
    scroll: UniformListScrollHandle,
    looping: bool,
    zoom: bool,
    collapsed: bool,
    origin: f64,
    geometry: Rc<Cell<(f32, f32)>>,
    drag: Option<(u64, u64)>,
    render: Rendered,
    tx: mpsc::Sender<(u64, Edit)>,
    rx: mpsc::Receiver<(u64, Rendered)>,
    revision: u64,
    pending: bool,
    status: String,
    file_rx: Option<mpsc::Receiver<String>>,
}
impl Editor {
    pub fn new(s: Setup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Setup {
            pcm,
            project: p,
            initial_frame,
            name,
            mut backend,
            output: out,
            samples,
            video,
            control,
        } = s;
        let t = Arc::new(Transport::default());
        t.set_gain(p.edit.output_db);
        t.seek(initial_frame);
        let mut cache = Cache::default();
        let render = cache.render(&pcm, &p.pcm, p.rate, &p.edit);
        let mut status =
            crate::tr("Пробел — запуск и пауза    ·    Протяни по волне для выделения").to_string();
        let device = if backend == "silent" {
            None
        } else {
            match Device::open(&backend, p.rate, render.samples.clone(), t.clone()) {
                Ok(d) => Some(d),
                Err(e) => {
                    eprintln!("Audio: {e}");
                    status = crate::i18n::message("Нет звука · {e}", &[format_args!("{e}")]);
                    backend = "silent".into();
                    None
                }
            }
        };
        let (tx, jobs) = mpsc::channel::<(u64, Edit)>();
        let (results, rx) = mpsc::channel();
        let id = p.pcm.clone();
        let rate = p.rate;
        std::thread::spawn(move || {
            while let Ok(mut job) = jobs.recv() {
                while let Ok(newest) = jobs.try_recv() {
                    job = newest
                }
                let output = cache.render(&pcm, &id, rate, &job.1);
                if results.send((job.0, output)).is_err() {
                    break;
                }
            }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let visible = (0..p.cues.len()).collect();
        window.set_window_title(&format!("Radour · {name}"));
        let view = layout::Workspace::open(layout::config_path(), video.is_some(), &mut status);
        Self {
            view,
            octave: 60,
            track: 0,
            gesture: None,
            control: control.map(control::start),
            video,
            samples,
            name,
            backend,
            out,
            p,
            hist: History::default(),
            t,
            device,
            tick: Instant::now(),
            focus,
            selected: 0,
            range: None,
            param: Param::Gain,
            editing: None,
            query: String::new(),
            searching: false,
            visible,
            scroll: UniformListScrollHandle::new(),
            looping: false,
            zoom: false,
            collapsed: false,
            origin: 0.,
            geometry: Rc::new(Cell::new((0., 1.))),
            drag: None,
            render,
            tx,
            rx,
            revision: 0,
            pending: false,
            status,
            file_rx: None,
        }
    }
    fn save_layout(&mut self) {
        self.view.save(&mut self.status)
    }

    fn clear_interaction(&mut self) {
        self.cancel_gesture();
        self.editing = None;
        self.searching = false;
        self.drag = None;
    }

    fn show(&mut self, panel: &str) {
        self.clear_interaction();
        self.view.panel = panel.into();
    }

    fn workspace(&mut self, mode: Mode) {
        self.clear_interaction();
        self.view.select(mode, &mut self.status);
    }

    fn has_editor(&self) -> bool {
        matches!(self.view.panel.as_str(), "editor" | "split")
    }

    fn target(&self) -> &Cue {
        self.range.as_ref().unwrap_or(&self.p.cues[self.selected])
    }
    fn pos(&self) -> u64 {
        self.t.position.load(Acquire)
    }
    fn playing(&self) -> bool {
        self.t.playing.load(Acquire)
    }
    fn frame_width(&self) -> f64 {
        (if self.zoom {
            self.p.frames.min(8 * self.p.rate as u64)
        } else {
            self.p.frames
        }) as f64
    }
    fn at(&self, x: Pixels) -> u64 {
        session::timeline_frame(
            x.into(),
            self.geometry.get(),
            self.origin,
            self.frame_width(),
            self.p.frames,
        )
    }
    fn update_loop(&self) {
        let c = self.target();
        self.t.set_loop(self.looping.then_some((c.start, c.end)));
    }
    fn choose(&mut self, i: usize) {
        self.selected = i;
        self.range = None;
        self.editing = None;
        self.searching = false;
        self.t.seek(self.target().start);
        self.update_loop();
        if let Some(ix) = self.visible.iter().position(|v| *v == i) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest)
        }
    }
    fn handle_drag(&mut self, x: Pixels) {
        if let Some((a, _)) = self.drag.take() {
            let b = self.at(x);
            if a.abs_diff(b) > self.p.rate as u64 / 25 {
                self.range = Some(Cue {
                    start: a.min(b),
                    end: a.max(b),
                    text: crate::tr("Выделение").into(),
                });
                self.t.seek(a.min(b));
                self.update_loop()
            } else {
                self.looping = false;
                self.range = None;
                if let Some(i) = self.p.cues.iter().position(|c| c.contains(a)) {
                    self.choose(i)
                }
                self.t.seek(a);
                self.update_loop()
            }
        }
    }
    fn change(&mut self, f: impl FnOnce(&mut Edit)) {
        self.hist.apply(&mut self.p.edit, f);
        self.refresh()
    }
    fn refresh(&mut self) {
        // An external edit can arrive while a local fader is being previewed.
        if matches!(self.gesture, Some(Gesture::Fader { .. })) {
            self.gesture = None;
            self.status = crate::tr("Перетаскивание отменено · проект изменился").into();
        }
        self.revision += 1;
        self.t.set_gain(self.p.edit.output_db);
        self.pending = self.tx.send((self.revision, self.p.edit.clone())).is_ok();
        if !self.pending {
            self.status = crate::tr("Рабочий поток остановился").into()
        }
    }
    fn process(&mut self, w: &mut Window) {
        self.poll_controls(w);
        let cursor = self.pos();
        let thumbnails = (self.has_editor() && (!self.zoom || !self.playing()))
            .then(|| (self.origin, self.frame_width()));
        if let Some(video) = &mut self.video {
            video.poll(
                w,
                cursor,
                self.p.rate,
                matches!(self.view.panel.as_str(), "video" | "split"),
                thumbnails,
                &mut self.status,
            )
        }
        let dt = self.tick.elapsed().as_secs_f64();
        self.tick = Instant::now();
        if let Some(dev) = self.device.as_mut() {
            dev.collect();
            if dev.pending() {
                w.request_animation_frame()
            }
        } else if self.playing() {
            let mut t = self.pos() + (dt * self.p.rate as f64).round() as u64;
            let c = self.target();
            if self.looping && t >= c.end {
                t = c.start + (t - c.start) % (c.end - c.start)
            }
            if t >= self.p.frames {
                t = self.p.frames;
                self.t.playing.store(false, Release)
            }
            self.t.position.store(t, Release)
        }
        while let Ok((rev, data)) = self.rx.try_recv() {
            if rev != self.revision {
                continue;
            }
            self.pending = false;
            if let Some(d) = self.device.as_mut() {
                d.publish(data.samples.clone())
            }
            self.render = data;
        }
        if let Some(rx) = &self.file_rx
            && let Ok(msg) = rx.try_recv()
        {
            self.status = msg;
            self.file_rx = None
        }
        let width = self.frame_width();
        let goal = (self.pos() as f64 - width * 0.42).clamp(0., self.p.frames as f64 - width);
        if self.drag.is_none() {
            if (self.origin - goal).abs() < 2. || !self.zoom {
                self.origin = goal
            } else {
                self.origin += (goal - self.origin) * (1. - (-dt.clamp(0.005, 0.06) * 17.).exp());
                w.request_animation_frame()
            }
        }
        if self.playing() || self.pending || self.file_rx.is_some() {
            w.request_animation_frame()
        }
    }
    fn save(&mut self, wav: bool) {
        if self.file_rx.is_some() {
            return;
        }
        if self.pending && wav {
            self.status = crate::tr("Дождись пересчёта звука").into();
            return;
        }
        let p = self.p.clone();
        let audio = self.render.samples.clone();
        let id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let name = format!("DAW Lab-{id}.{}", if wav { "wav" } else { "json" });
        let path = self.out.join(&name);
        let (tx, rx) = mpsc::channel();
        self.file_rx = Some(rx);
        self.status = crate::tr("Запись файла…").into();
        std::thread::spawn(move || {
            let msg = if wav {
                media::write(&path, &audio, p.rate, p.edit.output_db).map(|n| {
                    crate::i18n::message(
                        "{name} · клиппинг {n} отсч.",
                        &[format_args!("{name}"), format_args!("{n}")],
                    )
                })
            } else {
                media::save(&path, &p).map(|_| name)
            };
            let _ = tx.send(msg.unwrap_or_else(|e| {
                crate::i18n::message("Ошибка записи · {e}", &[format_args!("{e}")])
            }));
        });
    }
    fn act(&mut self, a: Action) {
        use self::Action::*;
        let e = &mut self.p.edit;
        match a {
            Play => {
                if !self.playing() {
                    self.tick = Instant::now();
                    if self.pos() >= self.p.frames {
                        self.t.seek(0)
                    }
                }
                self.t.playing.store(!self.playing(), Release)
            }
            Step(n) => {
                if let Some(ix) = session::step(self.selected, n, self.p.cues.len()) {
                    self.choose(ix)
                }
            }
            SeekStart => self.t.seek(self.target().start),
            Loop => {
                self.looping = !self.looping;
                self.update_loop();
                if self.looping {
                    self.t.seek(self.target().start)
                }
            }
            Zoom => self.zoom = !self.zoom,
            Collapse => {
                self.collapsed = !self.collapsed;
                self.editing = None;
            }
            Focus(param) => {
                self.track = 0;
                self.param = param;
                self.editing = None
            }
            Level(n) => {
                if e.spans.len() >= 10000 {
                    self.status = crate::tr("Достигнут предел правок").into();
                    return;
                }
                let c = self.range.as_ref().unwrap_or(&self.p.cues[self.selected]);
                self.hist.apply(e, |e| {
                    e.bypass = false;
                    e.adjust(c, self.param, n)
                });
                self.refresh()
            }
            Fader(n) => {
                self.hist
                    .apply(e, |e| session::set_level(e, 2, e.output_db + n));
                self.refresh()
            }
            Undo => {
                self.hist.undo(e);
                self.refresh()
            }
            Redo => {
                self.hist.redo(e);
                self.refresh()
            }
            Bypass => {
                self.hist.apply(e, |e| e.bypass = !e.bypass);
                self.refresh()
            }
            Rename => {
                self.track = 0;
                if !self.has_editor() && self.view.panel != "mixer" {
                    self.show("editor")
                }
                self.collapsed = false;
                self.searching = false;
                self.editing = Some(String::new())
            }
            Find => {
                if !matches!(self.view.panel.as_str(), "video" | "samples") {
                    if !self.has_editor() {
                        self.show("editor")
                    }
                    if !self.view.layout.regions {
                        self.view.layout.regions = true;
                        self.save_layout();
                    }
                }
                self.searching = true;
                self.editing = None
            }
            Save(wav) => self.save(wav),
        }
    }
    fn key(&mut self, e: &KeyDownEvent) {
        let k = &e.keystroke;
        let keys = Keys {
            writing: self.editing.is_some() || self.searching,
            dragging: self.gesture.is_some(),
            held: e.is_held,
            shift: k.modifiers.shift,
            command_modifier: k.modifiers.alt || k.modifiers.control || k.modifiers.platform,
        };
        match keys.resolve(k.key.as_str()) {
            Shortcut::Run(action) => self.act(action),
            Shortcut::Workspace(mode) => self.workspace(mode),
            Shortcut::ClearSelection => {
                self.query.clear();
                self.visible = (0..self.p.cues.len()).collect();
                self.range = None;
                self.update_loop();
            }
            Shortcut::CancelGesture => self.cancel_gesture(),
            Shortcut::Ignore => (),
            Shortcut::Text => self.text_key(e),
        }
    }

    fn text_key(&mut self, e: &KeyDownEvent) {
        let k = &e.keystroke;
        if k.key == "escape" {
            self.editing = None;
            if self.searching {
                self.query.clear();
                self.searching = false;
                self.visible = (0..self.p.cues.len()).collect()
            }
            return;
        }
        if k.key == "enter" {
            if let Some(txt) = self.editing.take() {
                if !txt.trim().is_empty() {
                    self.hist.apply(&mut self.p.edit, |v| {
                        v.labels[self.param as usize] = txt.trim().to_owned()
                    });
                    self.refresh()
                }
            } else {
                self.searching = false;
                if let Some(&ix) = self.visible.first() {
                    self.choose(ix)
                }
            }
            return;
        }
        let value = self.editing.as_mut().unwrap_or(&mut self.query);
        if k.key == "backspace" {
            value.pop();
        } else if value.chars().count() < 64 {
            if k.key == "space" {
                value.push(' ')
            } else if let Some(s) = &k.key_char {
                value.extend(s.chars().filter(|c| !c.is_control()).take(1))
            }
        }
        if self.searching {
            let q = self.query.to_lowercase();
            self.visible = self
                .p
                .cues
                .iter()
                .enumerate()
                .filter(|(_, c)| c.text.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect();
            if !self.visible.is_empty() {
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
        }
    }
}
fn button(
    cx: &Context<Editor>,
    id: &'static str,
    t: impl Into<SharedString>,
    active: bool,
    action: Action,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(25.))
        .border_1()
        .border_color(rgb(0x121212))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_sm()
        .bg(rgb(if active { MINT } else { BAR }))
        .text_color(rgb(if active { BASE } else { TEXT }))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(if active { 0xffbf77 } else { 0x56595d })))
        .on_click(cx.listener(move |v, _, w, cx| {
            v.focus.focus(w, cx);
            v.act(action);
            cx.notify()
        }))
        .child(t.into())
}
impl Editor {
    fn sidebar(&self, cx: &mut Context<Self>, width: u16) -> Div {
        let searching = self.searching;
        let search = if searching {
            format!("/   {}│", self.query)
        } else if self.query.is_empty() {
            crate::tr("/   Поиск регионов").into()
        } else {
            format!("/   {}    × Esc", self.query)
        };
        let n = self.visible.len();
        let list = uniform_list(
            "lines",
            n,
            cx.processor(|v, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let i = v.visible[ix];
                        let c = &v.p.cues[i];
                        let chosen = v.selected == i && v.range.is_none();
                        let now = c.contains(v.pos());
                        let gain = v.p.edit.local_db(c, Param::Gain);
                        let top = row()
                            .justify_between()
                            .child(label(
                                format!("{:02}     {}", i + 1, stamp(c.start, v.p.rate)),
                                if chosen || now { MINT } else { FAINT },
                                12.,
                            ))
                            .child(label(
                                if gain == 0 {
                                    String::new()
                                } else {
                                    crate::i18n::message("{gain:+} дБ", &[format_args!("{gain:+}")])
                                },
                                AMBER,
                                12.,
                            ));
                        div()
                            .id(("cue", i))
                            .w_full()
                            .h(px(54.))
                            .flex()
                            .flex_col()
                            .justify_center()
                            .px_2()
                            .gap_1()
                            .cursor_pointer()
                            .border_l_2()
                            .border_color(rgb(if now {
                                MINT
                            } else if chosen {
                                LILAC
                            } else {
                                PANEL
                            }))
                            .bg(rgb(if chosen { 0x463d33 } else { PANEL }))
                            .hover(|s| s.bg(rgb(0x393c40)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.choose(i);
                                cx.notify()
                            }))
                            .child(top)
                            .child(
                                label(
                                    c.text.replace('\n', " "),
                                    if now { MINT } else { TEXT },
                                    14.,
                                )
                                .truncate(),
                            )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        panel()
            .w(px(width.into()))
            .flex_none()
            .child(
                row()
                    .p_3()
                    .justify_between()
                    .child(label(crate::tr("Регионы"), TEXT, 19.).font_weight(FontWeight::SEMIBOLD))
                    .child(label(format!("{:02}", n), MINT, 15.)),
            )
            .child(
                div().px_2().pb_3().child(
                    button(cx, "find", search, searching, Action::Find)
                        .w_full()
                        .overflow_hidden()
                        .justify_start(),
                ),
            )
            .child(list)
            .child(
                label(crate::tr("↑ ↓   Переход       /   Поиск"), FAINT, 12.)
                    .px_2()
                    .py_2(),
            )
    }
    fn wave(&self, cx: &Context<Self>) -> Div {
        let audio = self.has_editor();
        let peaks = if audio {
            self.render.source_peaks.clone()
        } else {
            self.render.peaks.clone()
        };
        let geo = self.geometry.clone();
        let offset = self.origin;
        let width = self.frame_width();
        let len = self.p.frames as f64;
        let pos = self.pos();
        let (sa, sb) = self
            .drag
            .unwrap_or((self.target().start, self.target().end));
        let ranges = self.p.edit.spans.clone();
        let p = self.param;
        let rate = self.p.rate;
        let fg = if p == Param::Gain { AMBER } else { LILAC };
        let draw = canvas(
            move |b, _, _| {
                geo.set((b.origin.x.into(), b.size.width.into()));
            },
            move |b: Bounds<Pixels>, _, window, _| {
                let w = f32::from(b.size.width);
                let h = f32::from(b.size.height);
                let mut rect = |x: f32, y: f32, dx: f32, dy: f32, c: u32| {
                    let x2 = (x + dx).min(w);
                    let x = x.max(0.);
                    if x2 > x && dy > 0. {
                        window.paint_quad(fill(
                            Bounds::new(b.origin + point(px(x), px(y)), size(px(x2 - x), px(dy))),
                            rgb(c),
                        ))
                    }
                };
                let x = |t: f64| ((t - offset) / width) as f32 * w;
                let start = x(sa.min(sb) as f64);
                let end = x(sa.max(sb) as f64);
                rect(start, 0., end - start, h, 0x673e3d);
                let step = if width > 60. * rate as f64 {
                    10
                } else if width > 16. * rate as f64 {
                    2
                } else {
                    1
                };
                for i in (0..=((len / rate as f64) as u64)).step_by(step) {
                    let a = x(i as f64 * rate as f64);
                    rect(a, 0., 1., h, 0x5e5555);
                    rect(a, 0., 1., 7., FAINT)
                }
                let mid = h * 0.36;
                rect(0., mid, w, 1., 0x3c3434);
                let idx = |i: f32| {
                    ((offset + i as f64 / w as f64 * width) / (len / 1600.).ceil().max(1.)) as usize
                };
                for k in 0..w as usize {
                    let i = k as f32;
                    let lo = idx(i).min(peaks.len() - 1);
                    let hi = (idx(i + 1.) + 1).min(peaks.len());
                    let v = peaks[lo..hi].iter().copied().fold(0., f32::max);
                    let a = (v * 2.).min(1.).sqrt() * mid * 0.91;
                    rect(
                        i,
                        mid - a,
                        1.35,
                        2. * a,
                        if i >= start && i <= end {
                            0xe7b195
                        } else {
                            0xb38a89
                        },
                    )
                }
                let base = h * 0.83;
                rect(0., h * 0.69, w, 1., 0x78605c);
                rect(0., base, w, 1., fg);
                for s in ranges.iter().filter(|s| s.param == p) {
                    let a = x(s.start as f64);
                    let z = x(s.end as f64);
                    let y = base - (s.db as f32 * h * 0.011).clamp(-h * 0.144, h * 0.125);
                    rect(a, base.min(y), z - a, (base - y).abs(), 0x594637);
                    rect(a, y, z - a, 2., fg);
                    rect(a - 2., y - 2., 5., 5., fg);
                    rect(z - 2., y - 2., 5., 5., fg);
                }
                rect(start, 0., 1., h, 0xe06667);
                rect(end, 0., 1., h, 0xe06667);
                let a = x(pos as f64);
                rect(a - 1., 0., 2., h, 0xff373b);
                rect(a - 4., 0., 8., 5., 0xff373b)
            },
        )
        .size_full();
        div()
            .flex_1()
            .min_h(px(if self.view.panel == "split" {
                98.
            } else {
                124.
            }))
            .bg(rgb(0x433f40))
            .overflow_hidden()
            .rounded_sm()
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.track = 0;
                    let a = v.at(e.position.x);
                    v.drag = Some((a, a));
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if let Some((a, _)) = v.drag {
                    v.drag = Some((a, v.at(e.position.x)));
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, _, cx| {
                    v.handle_drag(e.position.x);
                    cx.notify()
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if v.drag.take().is_some() {
                        cx.notify()
                    }
                }),
            )
            .child(draw)
    }
    fn chain(&self, cx: &Context<Self>) -> Div {
        use self::Action::*;
        let e = &self.p.edit;
        let db = e.local_db(self.target(), self.param);
        let param = if self.param == Param::Gain {
            crate::tr("Уровень")
        } else {
            crate::tr("Насыщение")
        };
        let header = row()
            .justify_between()
            .child(label(crate::tr("Вставки аудио"), TEXT, 15.).font_weight(FontWeight::SEMIBOLD))
            .child(
                row()
                    .child(label(
                        if self.pending {
                            crate::tr("Расчёт…")
                        } else if self.render.hit {
                            crate::tr("Из кэша")
                        } else {
                            crate::tr("В памяти")
                        },
                        FAINT,
                        12.,
                    ))
                    .child(button(
                        cx,
                        "bypass",
                        if e.bypass {
                            crate::tr("В обход")
                        } else {
                            "A/B"
                        },
                        e.bypass,
                        Bypass,
                    ))
                    .child(button(
                        cx,
                        "fold",
                        if self.collapsed {
                            crate::tr("Развернуть")
                        } else {
                            crate::tr("Свернуть")
                        },
                        false,
                        Collapse,
                    )),
            );
        let mode = self.param as usize;
        let names = if let Some(t) = &self.editing {
            row()
                .child(
                    label(
                        crate::i18n::message("Новое имя   {t}│", &[format_args!("{t}")]),
                        MINT,
                        15.,
                    )
                    .truncate()
                    .flex_1(),
                )
                .child(label("Enter   /   Esc", FAINT, 13.))
        } else {
            row()
                .child(
                    button(
                        cx,
                        "gain",
                        format!("1   {}", e.labels[0]),
                        mode == 0,
                        Focus(Param::Gain),
                    )
                    .flex_1()
                    .overflow_hidden(),
                )
                .child(label("→", FAINT, 16.))
                .child(
                    button(
                        cx,
                        "drive",
                        format!("2   {}", e.labels[1]),
                        mode == 1,
                        Focus(Param::Drive),
                    )
                    .flex_1()
                    .overflow_hidden(),
                )
                .child(button(cx, "rename", crate::tr("Имя  F2"), false, Rename))
        };
        let level = row()
            .gap(px(3.))
            .justify_between()
            .child(
                row()
                    .gap(px(3.))
                    .child(label(param, if mode == 0 { AMBER } else { LILAC }, 14.))
                    .child(button(cx, "minus", "−", false, Level(-1)))
                    .child(
                        label(
                            crate::i18n::message("{db:+} дБ", &[format_args!("{db:+}")]),
                            TEXT,
                            15.,
                        )
                        .w(px(57.))
                        .text_center(),
                    )
                    .child(button(cx, "plus", "+", false, Level(1)))
                    .child(button(cx, "lift", crate::tr("+3 дБ"), false, Level(3))),
            )
            .child(
                row()
                    .gap(px(3.))
                    .child(label(crate::tr("Выход"), FAINT, 13.))
                    .child(button(cx, "outminus", "−", false, Fader(-1)))
                    .child(
                        label(
                            crate::i18n::message("{:+} дБ", &[format_args!("{:+}", self.level(2))]),
                            TEXT,
                            14.,
                        )
                        .w(px(52.))
                        .text_center(),
                    )
                    .child(button(cx, "outplus", "+", false, Fader(1))),
            );
        panel()
            .p_2()
            .gap_2()
            .flex_none()
            .child(header)
            .when(!self.collapsed, |s| s.child(names).child(level))
    }
}
