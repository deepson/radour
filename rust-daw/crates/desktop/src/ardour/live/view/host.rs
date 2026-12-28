// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-15/16. One private X display for the live Wine process tree.
//! Native helpers can have independent displays. Never read a user's screen.
use super::host_keys::Keyboard;
use super::*;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::rc::Rc;

use daw_control::engine::{NativeAudio, PluginAudio, WindowsAudio};

fn audio_warning(name: &str, a: PluginAudio) -> Option<String> {
    if a.failed > 0 {
        Some(crate::i18n::message(
            "{name} сбой {}",
            &[format_args!("{name}"), format_args!("{}", a.failed)],
        ))
    } else if a.skipped > 0 {
        Some(crate::i18n::message(
            "{name} обход {}",
            &[format_args!("{name}"), format_args!("{}", a.skipped)],
        ))
    } else if a.late > 0 {
        Some(crate::i18n::message(
            "{name} поздно {}",
            &[format_args!("{name}"), format_args!("{}", a.late)],
        ))
    } else {
        None
    }
}

impl Live {
    pub(super) fn host_audio_alert(&self, compact: bool) -> Option<Stateful<Div>> {
        let families = [
            ("VST", self.host.audio),
            ("ACE", self.host.native_audio.map(|n| n.counts)),
        ];
        let (name, a) = families
            .into_iter()
            .filter_map(|(name, stats)| Some((name, stats?)))
            .max_by_key(|(_, a)| (a.failed > 0, a.skipped > 0, a.late > 0))?;
        let text = audio_warning(name, a)?;
        let ink = match (compact, a.failed > 0 || a.skipped > 0) {
            (true, _) => self.colors().alert(),
            (false, true) => RED,
            (false, false) => GOLD,
        };
        let mut hint = String::new();
        for (name, stats) in families {
            if let Some(a) = stats {
                hint.push_str(&crate::i18n::message("{name} с запуска движка\nПоздних ответов со звуком  {}\nВызовов без обработки  {}\nСейчас отключено мостов  {}\n", &[format_args!("{name}"),format_args!("{}",a.late),format_args!("{}",a.skipped),format_args!("{}",a.failed)]));
            }
        }
        hint.push_str(crate::tr(
            "Считаются вызовы всех вставок. Целостность записи проверяйте отдельно.",
        ));
        let hint: SharedString = hint.into();
        Some(
            label(text, ink)
                .id(if compact { "vst-bottom" } else { "vst-top" })
                .tooltip(move |_, app| app.new(|_| icons::Hint(hint.clone())).into()),
        )
    }
}

pub(super) fn host_dir() -> Option<PathBuf> {
    Some(
        std::env::current_exe()
            .ok()?
            .parent()?
            .parent()?
            .join("host"),
    )
}
fn directory() -> Option<PathBuf> {
    Some(daw_control::engine::windows_data_home()?.join("dawlab9/windows"))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    pub realtime: bool,
    pub group: u8,
    pub isolate_reverb: bool,
    pub exceptions: std::collections::BTreeMap<String, u8>,
    pub system: bool,
    pub thumbnails: bool,
    pub fps: u8,
    pub zoom: u8,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            realtime: true,
            group: 0,
            isolate_reverb: false,
            exceptions: Default::default(),
            system: false,
            thumbnails: true,
            fps: 30,
            zoom: 0,
        }
    }
}
impl Settings {
    fn load() -> Self {
        let read = || {
            let path = directory()?.join("host.json");
            if path.metadata().ok()?.len() > 262144 {
                return None;
            }
            let s: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
            (matches!(s.fps, 15 | 30 | 60)
                && s.group <= 2
                && s.exceptions.values().all(|&mode| mode <= 2)
                && s.zoom <= 3)
                .then_some(s)
        };
        read().unwrap_or_default()
    }
    pub(super) fn save(&self) -> std::io::Result<()> {
        let root =
            directory().ok_or_else(|| std::io::Error::other(crate::tr("Нет каталога настроек")))?;
        let mut dirs = std::fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(&root)?;
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        serde_json::to_writer(&mut file, self)?;
        file.persist(root.join("host.json"))?;
        Ok(())
    }
    pub fn scale(&self, system: f32) -> f32 {
        match self.zoom {
            1 => 1.,
            2 => 1.5,
            3 => 2.,
            _ => system.clamp(1., 4.),
        }
    }
}
enum Frame {
    Same,
    Empty,
    Image(Arc<RenderImage>, u32, u32),
}
// A request owns its reply channel. Dropping an editor also drops its
// outstanding result, even if a new editor immediately reuses the slot.
struct Packet {
    command: String,
    reply: Option<mpsc::Sender<Frame>>,
}
#[derive(Clone)]
struct Endpoint {
    worker: mpsc::Sender<Packet>,
    slot: Option<u64>,
}
impl Endpoint {
    fn send(&self, command: String) {
        let command = match self.slot {
            Some(id) => command
                .lines()
                .map(|line| format!("{id} {line}\n"))
                .collect(),
            None => command,
        };
        let _ = self.worker.send(Packet {
            command,
            reply: None,
        });
    }
    fn capture(&self, force: bool) -> Receiver<Frame> {
        let (reply, rx) = mpsc::channel();
        let command = match self.slot {
            Some(id) => format!("{id} f{}\n", u8::from(force)),
            None => if force { "f!\n" } else { "f\n" }.into(),
        };
        let _ = self.worker.send(Packet {
            command,
            reply: Some(reply),
        });
        rx
    }
}
pub(super) struct Screen {
    name: String,
    auth: PathBuf,
    tx: Endpoint,
}
impl Screen {
    pub(super) fn connect() -> std::io::Result<Self> {
        Self::open(false)
    }
    fn open(inserts: bool) -> std::io::Result<Self> {
        let dir = tempfile::Builder::new().prefix("dawlab-ui-").tempdir()?;
        let auth = dir.path().join("Xauthority");
        let binary = host_dir()
            .ok_or_else(|| std::io::Error::other(crate::tr("Отсутствует хост")))?
            .join("dawlab-editor-display");
        let mut child = Command::new(binary)
            .arg(&auth)
            .args(inserts.then_some("--inserts"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut input = child.stdin.take().unwrap();
        let mut name = String::new();
        if output.read_line(&mut name).is_err()
            || !name.starts_with(':')
            || name[1..].trim().parse::<u16>().is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(crate::tr(
                "Нет виртуального экрана плагина (Xvfb)",
            )));
        }
        let (tx, commands) = mpsc::channel::<Packet>();
        std::thread::spawn(move || {
            let run = || -> std::io::Result<()> {
                for packet in commands {
                    input.write_all(packet.command.as_bytes())?;
                    let Some(reply) = packet.reply else { continue };
                    let mut buf = [0u8; 8];
                    output.read_exact(&mut buf)?;
                    let width = u32::from_ne_bytes(buf[..4].try_into().unwrap());
                    let height = u32::from_ne_bytes(buf[4..].try_into().unwrap());
                    let frame = match (width, height) {
                        (0, 0) => Frame::Same,
                        (0, 1) => Frame::Empty,
                        (1..=2880, 1..=1800) => {
                            let mut pixels = image::RgbaImage::new(width, height);
                            output.read_exact(&mut pixels)?;
                            Frame::Image(
                                Arc::new(RenderImage::new([image::Frame::new(pixels)])),
                                width,
                                height,
                            )
                        }
                        _ => break,
                    };
                    let _ = reply.send(frame);
                }
                Ok(())
            };
            let _ = run();
            drop(input);
            let _ = child.wait();
            drop(dir);
        });
        Ok(Self {
            name: name.trim().into(),
            auth,
            tx: Endpoint {
                worker: tx,
                slot: None,
            },
        })
    }
    pub(super) fn assign(&self, cmd: &mut Command) {
        cmd.env("DISPLAY", &self.name)
            .env("XAUTHORITY", &self.auth)
            .env_remove("WAYLAND_DISPLAY");
    }
}
pub(crate) struct Setup {
    settings: Settings,
    windows: Option<Screen>,
}
pub(crate) fn prepare() -> Setup {
    let settings = Settings::load();
    let mut windows = None;
    if cfg!(target_os = "linux")
        && !settings.system
        && std::env::var_os("DAWLAB_HOST_SCREEN").as_deref()
            != Some(std::ffi::OsStr::new("desktop"))
        && std::env::var_os("DAWLAB_DISABLE_WINDOWS").as_deref() != Some(std::ffi::OsStr::new("1"))
    {
        match Screen::open(true) {
            Ok(s) => {
                daw_control::engine::set_editor_display(s.name.clone(), s.auth.clone());
                windows = Some(s)
            }
            Err(e) => eprintln!("Окна Wine через системный дисплей · {e}"),
        }
    }
    Setup { settings, windows }
}
#[derive(Clone)]
struct ImageView {
    image: Option<Arc<RenderImage>>,
    width: u32,
    height: u32,
    tx: Endpoint,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    held: Rc<Cell<u8>>,
}
impl ImageView {
    fn position(&self, pos: Point<Pixels>) -> (i32, i32) {
        let b = self.bounds.get();
        let map = |a: Pixels, x: Pixels, size: Pixels, n: u32| {
            ((f32::from(a - x) / f32::from(size).max(1.)) * n as f32).floor() as i32
        };
        (
            map(pos.x, b.origin.x, b.size.width, self.width),
            map(pos.y, b.origin.y, b.size.height, self.height),
        )
    }
    fn motion(&self, pos: Point<Pixels>) {
        let (x, y) = self.position(pos);
        self.tx.send(format!("m{x} {y}\n"));
    }
    fn button(&self, pos: Point<Pixels>, b: u8, down: bool) {
        if !down && self.held.get() != b {
            return;
        }
        self.motion(pos);
        self.held.set(if down { b } else { 0 });
        self.tx.send(format!("b{b} {}\n", down as u8));
    }
    fn render(&self, w: f32, h: f32, keyboard: Option<Rc<Keyboard>>) -> Div {
        let Some(image) = &self.image else {
            return div().child(label(crate::tr("Открываю интерфейс…"), MUTED));
        };
        let rect = self.bounds.clone();
        let mut surface = div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .child(img(image.clone()).size_full().object_fit(ObjectFit::Fill))
            .child(
                canvas(move |b, _, _| rect.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_move({
                let v = self.clone();
                move |e, _, _| v.motion(e.position)
            })
            .on_scroll({
                let v = self.clone();
                move |e, _, cx| {
                    let delta = e.delta.pixel_delta(px(16.));
                    if delta.y != px(0.) {
                        let b = if delta.y > px(0.) { 4 } else { 5 };
                        v.motion(e.position);
                        v.tx.send(format!("b{b} 1\nb{b} 0\n"));
                        cx.stop_propagation();
                    }
                }
            });
        if let Some(keys) = keyboard.clone() {
            surface = surface.on_mouse_down_out(move |_, _, _| keys.blur());
        }
        for (mouse, b) in [
            (MouseButton::Left, 1),
            (MouseButton::Middle, 2),
            (MouseButton::Right, 3),
        ] {
            let select = keyboard.clone();
            let (mut_down, mut_up, out) = (self.clone(), self.clone(), self.clone());
            surface = surface
                .on_mouse_down(mouse, move |e, _, cx| {
                    if let Some(keys) = &select {
                        keys.select();
                    }
                    mut_down.button(e.position, b, true);
                    cx.stop_propagation();
                })
                .on_mouse_up(mouse, move |e, _, cx| {
                    if mut_up.held.get() == b {
                        mut_up.button(e.position, b, false);
                        cx.stop_propagation();
                    }
                })
                .on_mouse_up_out(mouse, move |e, _, _| out.button(e.position, b, false));
        }
        surface
    }
}
struct PopupView {
    owner: WindowHandle<Live>,
    token: u64,
    keys: Rc<Keyboard>,
    rendered_keyboard: bool,
    theme: Option<cinema::Theme>,
    frame: ImageView,
    title: String,
    focus: FocusHandle,
}
impl Render for PopupView {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let area = w.viewport_size();
        let width = f32::from(area.width).max(1.);
        let height = (f32::from(area.height) - 26.).max(1.);
        let f = (width / self.frame.width as f32).min(height / self.frame.height as f32);
        let owner = self.owner;
        let token = self.token;
        self.rendered_keyboard = self.keys.enabled();
        // Keep the native pixels and their input mapping untouched. Only the
        // GPUI decoration and letterbox follow the session window's palette.
        let colors = self.theme.map(cinema::Theme::palette);
        let ink = colors.map_or(INK, |c| c.text);
        stack()
            .size_full()
            .bg(rgb(colors.map_or(BLACK, |c| c.base)))
            .track_focus(&self.focus)
            .on_key_down(move |event, _, cx| {
                // Use the owning DAW window for full-screen, user bindings,
                // transport, dialogs and repeat suppression. Do not steal focus.
                cx.stop_propagation();
                let _ = owner.update(cx, |live, main, cx| {
                    let Some(p) = live
                        .host
                        .panels
                        .iter()
                        .find(|p| p.token == token && p.detached && !p.closing)
                    else {
                        return;
                    };
                    if !live.plugin_key(p, event) {
                        live.key(event, main, cx);
                        cx.notify();
                    }
                });
            })
            .child(
                pack()
                    .bg(rgb(colors.map_or(BAR, |c| c.panel)))
                    .when_some(colors, |b, c| b.border_b_1().border_color(rgb(c.edge)))
                    .h(px(26.))
                    .flex_none()
                    .child(
                        label(self.title.clone(), ink)
                            .min_w_0()
                            .cursor_move()
                            .pl_2()
                            .flex_1()
                            .truncate()
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move()),
                    )
                    .child(
                        self.keys
                            .button("plugin-keyboard", true)
                            .when_some(colors, |b, c| {
                                let active = self.keys.enabled();
                                b.bg(rgb(if active { c.hot() } else { c.button }))
                                    .text_color(rgb(if active { c.accent } else { c.text }))
                                    .border_color(rgb(if active { c.accent } else { c.edge }))
                            }),
                    )
                    .child(
                        label("    ×    ", ink)
                            .flex_none()
                            .when_some(colors, |b, c| {
                                b.rounded(px(4.))
                                    .hover(move |b| b.text_color(rgb(c.alert())).bg(rgb(c.button)))
                            })
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.remove_window()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(self.frame.render(
                        self.frame.width as f32 * f,
                        self.frame.height as f32 * f,
                        None,
                    ))
                    .child(
                        label("◢", colors.map_or(MUTED, |c| c.sub))
                            .absolute()
                            .bottom_0()
                            .right_0()
                            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                cx.stop_propagation();
                                w.start_window_resize(ResizeEdge::BottomRight)
                            }),
                    ),
            )
    }
}
// Each panel owns exactly one live insert, its input target, private frame
// stream and optional GPUI window. Wine panels share only the display worker.
struct Panel {
    keys: Rc<Keyboard>,
    route: String,
    id: String,
    uri: String,
    token: u64,
    windows: Option<u64>,
    native: Option<Screen>,
    launch: Option<Receiver<std::io::Result<Screen>>>,
    started: bool,
    closing: bool,
    view: Option<ImageView>,
    pending: Option<Receiver<Frame>>,
    popup: Option<WindowHandle<PopupView>>,
    detached: bool,
    opening: bool,
    since: Instant,
    last: Instant,
}
impl Panel {
    fn matches(&self, r: &str, s: &str) -> bool {
        self.route == r && self.id == s
    }
    fn status(&self) -> Value {
        let v = self.view.as_ref().filter(|v| v.image.is_some());
        json!({"target":[self.route,self.id],"floating":self.detached,"windows":self.windows.is_some(),
        "closing":self.closing, "plugin_keyboard":self.keys.enabled(), "size":v.map(|v|[v.width,v.height]),
        "bounds":v.map(|v| {
            let b=v.bounds.get();
            [f32::from(b.origin.x),f32::from(b.origin.y),f32::from(b.size.width),f32::from(b.size.height)]
        })})
    }
}
pub(super) struct Rack {
    owner: WindowHandle<Live>,
    pub(super) audio: Option<WindowsAudio>,
    pub(super) native_audio: Option<NativeAudio>,
    key_target: Rc<Cell<Option<u64>>>,
    pub settings: Settings,
    observed: std::sync::Weak<daw_control::engine::Music>,
    lost_slot: Option<String>,
    windows: Option<Screen>,
    panels: Vec<Panel>,
    epoch: u64,
    pub details: bool,
    pub message: String,
    pub thumbnails: HashMap<String, Arc<RenderImage>>,
    pictures: Receiver<(String, Arc<RenderImage>)>,
    updates: mpsc::Sender<(String, Arc<RenderImage>)>,
    pub scroll: ScrollHandle,
}
impl Rack {
    pub fn new(init: Setup, owner: WindowHandle<Live>) -> Self {
        let (updates, pictures) = mpsc::channel();
        Self {
            owner,
            audio: None,
            native_audio: None,
            key_target: Default::default(),
            updates,
            pictures,
            message: String::new(),
            thumbnails: Default::default(),
            settings: init.settings,
            observed: Default::default(),
            lost_slot: None,
            windows: init.windows,
            panels: Vec::new(),
            epoch: 0,
            details: false,
            scroll: Default::default(),
        }
    }
    fn panel(&self, r: &str, s: &str) -> Option<&Panel> {
        self.panels.iter().find(|p| p.matches(r, s))
    }
    pub fn blur(&self) {
        self.key_target.set(None);
    }
    pub fn keyboard_button(&self, r: &str, s: &str, index: usize) -> Option<Stateful<Div>> {
        let p = self.panel(r, s)?;
        (!p.detached && !p.closing).then(|| p.keys.button(("device-keyboard", index), false))
    }
    pub fn set_keyboard(&self, route: &str, slot: &str, enabled: bool) -> Result<(), String> {
        let p = self
            .panel(route, slot)
            .filter(|p| !p.closing)
            .ok_or(crate::tr("Откройте редактор в GPUI"))?;
        p.keys.set(enabled, p.detached);
        Ok(())
    }
    pub fn request_close(&mut self, r: &str, s: &str) -> bool {
        if let Some(p) = self.panels.iter_mut().find(|p| p.matches(r, s)) {
            p.keys.blur();
            p.closing = true;
            true
        } else {
            false
        }
    }
    pub fn active(&self) -> bool {
        !self.panels.is_empty()
    }
    pub fn private(&self) -> bool {
        self.windows.is_some()
    }
    pub fn is(&self, r: &str, s: &str) -> bool {
        self.panel(r, s).is_some()
    }
    pub fn inline(&self, r: &str, s: &str) -> bool {
        self.panel(r, s).is_some_and(|p| !p.detached)
    }
    pub fn native(&self, r: &str, s: &str) -> Option<&Screen> {
        self.panel(r, s)?.native.as_ref()
    }
    pub fn status(&self) -> Value {
        // Preserve the single-editor response for earlier clients.
        let mut status =
            self.panels.last().map(Panel::status).unwrap_or_else(
                || json!({"target":null,"size":null,"bounds":null,"floating":false}),
            );
        status["private"] = json!(self.private());
        status["audio"] = json!(self.audio);
        status["native_audio"] = json!(self.native_audio);
        status["settings"] = json!(self.settings);
        status["editors"] = Value::Array(self.panels.iter().map(Panel::status).collect());
        status
    }
    pub fn width(&self, r: &str, s: &str, h: f32) -> f32 {
        self.panel(r, s)
            .and_then(|p| p.view.as_ref())
            .map_or(390., |v| {
                ((h - 76.).max(60.) * v.width as f32 / v.height as f32 + 8.).clamp(355., 970.)
            })
    }
    pub fn card(&self, r: &str, s: &str, w: f32, h: f32) -> Div {
        let mut body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .bg(rgb(BLACK))
            .overflow_hidden();
        if let Some((p, v)) = self.panel(r, s).and_then(|p| Some((p, p.view.as_ref()?))) {
            let scale = ((w - 6.) / v.width as f32).min((h - 73.).max(24.) / v.height as f32);
            body = body.child(v.render(
                scale * v.width as f32,
                scale * v.height as f32,
                Some(p.keys.clone()),
            ));
        } else {
            body = body.child(label(crate::tr("Открываю интерфейс…"), MUTED));
        }
        body
    }
}
impl Live {
    fn plugin_key(&self, p: &Panel, event: &KeyDownEvent) -> bool {
        // Preserve the main window's emergency stop during an active capture.
        if !p.keys.enabled() || self.capture_stop_key(event) {
            return false;
        }
        if let Some(v) = &p.view
            && let Some(packet) = host_keys::chord(&event.keystroke)
        {
            v.tx.send(packet);
        }
        // Never allow an untranslatable character to trigger a DAW action.
        true
    }
    pub(super) fn inline_plugin_key(&self, k: &KeyDownEvent) -> bool {
        let Some(token) = self.host.key_target.get() else {
            return false;
        };
        if self.installer.open
            || self.manager.is_some()
            || self.chain_queue.is_some()
            || self.menu.is_some()
            || self.settings.is_some()
            || self.preferences.is_some()
            || self.floating.is_some()
            || self.session_dialog.is_some()
            || self.import_dialog.is_some()
            || self.review_panel.is_some()
            || self.cue_text.is_some()
            || self.version_dialog.is_some()
            || self.export_dialog.is_some()
            || self.numeric.is_some()
            || self.channels.is_some()
            || self.duplicate.is_some()
            || self.removing.is_some()
            || self.inspector.is_some()
            || self.gesture.is_some()
            || self.shuttle.held()
        {
            self.host.blur();
            return false;
        }
        self.host
            .panels
            .iter()
            .find(|p| {
                p.token == token
                    && !p.detached
                    && !p.closing
                    && self.inline_visible(&p.route, &p.id)
            })
            .is_some_and(|p| self.plugin_key(p, k))
    }
    fn inline_visible(&self, route: &str, id: &str) -> bool {
        self.views.current.devices
            && !self.folded.contains(id)
            && matches!(
                self.views.current.page,
                Page::Editor | Page::Mixer | Page::Split
            )
            && self
                .state
                .as_ref()
                .and_then(|s| self.selected_strip(s))
                .is_some_and(|s| s.id == route)
    }
    pub(super) fn rack_open(
        &mut self,
        route: &str,
        id: &str,
        detached: bool,
    ) -> Result<(), String> {
        let slot = self
            .inline_slot(route, id)
            .ok_or(crate::tr("Вставка недоступна"))?;
        if slot.frozen || !native_ui::supported(slot) {
            return Err(crate::tr("Нет редактора этой вставки").into());
        }
        let win = slot.windows;
        if win && !self.host.private() {
            return Err(
                crate::tr("Выберите встроенный экран Windows и заново откройте сессию").into(),
            );
        }
        if let Some(i) = self.host.panels.iter().position(|p| p.matches(route, id)) {
            let mut p = self.host.panels.remove(i);
            if p.closing {
                // Re-expansion may race the previous close revision. In
                // that case wait for the revision, then re-open the slot.
                p.started &= self.editor_visible(route, id) && !(win && self.waiting);
                p.closing = false;
            }
            if p.detached != detached {
                p.keys.blur();
            }
            p.detached = detached;
            self.host.panels.push(p);
        } else {
            let uri = slot.uri.clone();
            let windows = if win {
                Some(
                    id.parse::<u64>()
                        .map_err(|_| crate::tr("Нет номера вставки Windows"))?,
                )
            } else {
                None
            };
            if self
                .host
                .panels
                .iter()
                .filter(|p| p.windows.is_some() == win)
                .count()
                >= 8
            {
                return Err(if win {
                    crate::tr("Открыто восемь редакторов Windows")
                } else {
                    crate::tr("Открыто восемь нативных редакторов")
                }
                .into());
            }
            if self.editor_visible(route, id) {
                if self
                    .native_ui
                    .iter()
                    .any(|e| e.target() == (route, id) && e.pending())
                {
                    return Err(crate::tr("Завершите изменение параметра").into());
                }
                self.dispatch_editor(route, id, false)?;
            }
            let launch = if win {
                None
            } else {
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(Screen::connect());
                });
                Some(rx)
            };
            self.host.epoch += 1;
            self.host.panels.push(Panel {
                keys: Rc::new(Keyboard::new(self.host.epoch, self.host.key_target.clone())),
                route: route.into(),
                id: id.into(),
                uri,
                token: self.host.epoch,
                windows,
                native: None,
                launch,
                started: false,
                closing: false,
                view: None,
                pending: None,
                popup: None,
                detached,
                opening: false,
                since: Instant::now(),
                last: Instant::now(),
            });
        }
        if !detached {
            if self.selected != route {
                self.choose(route);
            }
            self.folded.remove(id);
            let cinema = self.cinema();
            self.change(|p| {
                if !matches!(p.page, Page::Editor | Page::Mixer | Page::Split)
                    || (cinema && p.page == Page::Split)
                {
                    p.page = Page::Editor;
                }
                if !p.devices
                    || p.tray == Layout::default().tray
                    || (cinema && p.tray == cinema::TRAY_HEIGHT)
                {
                    p.tray = p.tray.max(360);
                }
                p.devices = true;
            });
        }
        self.floating = None;
        self.dismiss_menu();
        Ok(())
    }
    pub(super) fn show_chain(&mut self, route: &str, open: bool) -> Result<(), String> {
        let strip = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == route))
            .ok_or(crate::tr("Нет канала"))?;
        if !open {
            for p in &mut self.host.panels {
                if p.route == route && !p.detached {
                    p.closing = true;
                }
            }
            return Ok(());
        }
        let keys = strip
            .slots
            .iter()
            .filter(|s| s.kind == "fx" && !s.frozen && native_ui::supported(s))
            .map(|s| s.id.clone())
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return Err(crate::tr("У этих вставок доступны только регуляторы").into());
        }
        let total = keys.len();
        let mut skipped = Vec::new();
        for key in keys {
            if let Err(e) = self.rack_open(route, &key, false) {
                skipped.push(e);
            }
        }
        if skipped.len() == total {
            return Err(skipped.remove(0));
        }
        self.host.scroll.set_offset(point(px(0.), px(0.)));
        if !skipped.is_empty() {
            self.status = crate::i18n::message(
                "Пропущено {} · {}",
                &[
                    format_args!("{}", skipped.len()),
                    format_args!("{}", skipped[0]),
                ],
            );
        }
        Ok(())
    }
    fn remove_surface(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut p = self.host.panels.remove(i);
        p.keys.blur();
        if let Some(h) = p.popup.take() {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
        if let Some(v) = p.view.take() {
            if p.windows.is_some() {
                v.tx.send("q\n".into());
            }
            if let Some(img) = v.image {
                cx.drop_image(img, None);
            }
        }
        cx.notify();
    }
    pub(super) fn poll_rack(&mut self, cx: &mut Context<Self>) {
        // Only inspect a newly published graph. A failed native processor
        // reports the short VST display even if its editor was never opened.
        if let Some(state) = self.state.as_ref()
            && self.host.observed.as_ptr() != Arc::as_ptr(&state.music)
        {
            self.host.observed = Arc::downgrade(&state.music);
            let lost = state
                .music
                .console
                .iter()
                .flat_map(|strip| &strip.slots)
                .find(|slot| slot.windows && slot.controls.iter().any(|c| c.display == "VST ERR"));
            if let Some(slot) = lost {
                if self.host.lost_slot.as_ref() != Some(&slot.id) {
                    self.host.lost_slot = Some(slot.id.clone());
                    self.status = crate::i18n::message(
                        "Сбой Windows VST «{}». Эффект пропущен. Для восстановления откройте сохранённую копию заново.",
                        &[format_args!("{}", slot.name)],
                    );
                    cx.notify();
                }
            } else {
                self.host.lost_slot = None;
            }
        }
        // An unrelated preview becoming ready must not redraw the timeline.
        let mut current = None;
        for (uri, frame) in self.host.pictures.try_iter().take(6) {
            if self.host.settings.thumbnails
                && let Some(q) = &self.chain_queue
                && let Some(s) = self.state.as_ref()
                && *current.get_or_insert_with(|| q.selected_uri(s, &self.views.current))
                    == Some(&uri)
            {
                cx.notify();
            }
            if let Some(old) = self.host.thumbnails.insert(uri, frame) {
                cx.drop_image(old, None);
            }
        }
        let mut i = 0;
        while i < self.host.panels.len() {
            let keep = if self.closing || self.failed || self.offline {
                false
            } else {
                match self.poll_surface(i, cx) {
                    Ok(keep) => keep,
                    Err(message) => {
                        self.status = message;
                        let p = &mut self.host.panels[i];
                        p.closing = true;
                        cx.notify();
                        p.started
                    }
                }
            };
            if keep {
                i += 1;
            } else {
                self.remove_surface(i, cx);
            }
        }
    }

    fn poll_surface(&mut self, i: usize, cx: &mut Context<Self>) -> Result<bool, String> {
        let p = &self.host.panels[i];
        let (route, id) = (p.route.clone(), p.id.clone());
        if self
            .inline_slot(&route, &id)
            .is_none_or(|s| s.frozen || s.uri != p.uri)
        {
            return Ok(false);
        }
        let win = p.windows.is_some();
        let visible = self.editor_visible(&route, &id);
        // libardour serializes live commands with revisions. Allow rapid
        // clicks or an entire chain to queue while another insert opens.
        let blocked = win
            && (self.waiting
                || self.arming
                || self.fader_pass().is_some()
                || self
                    .state
                    .as_ref()
                    .is_some_and(|s| s.punch.is_some() || s.snap.session.transport.exporting()));
        if p.closing {
            if !p.started {
                return Ok(false);
            }
            if blocked {
                return Ok(true);
            }
            if visible {
                self.dispatch_editor(&route, &id, false)?;
                return Ok(true);
            }
            return Ok(false);
        }
        if !p.started {
            if blocked {
                return Ok(true);
            }
            if let Some(rx) = &p.launch {
                match rx.try_recv() {
                    Ok(Ok(screen)) => {
                        self.host.panels[i].native = Some(screen);
                        self.host.panels[i].launch = None;
                    }
                    Err(mpsc::TryRecvError::Empty) => return Ok(true),
                    _ => return Err(crate::tr("Не удалось открыть встроенный дисплей").into()),
                }
            }
            self.dispatch_editor(&route, &id, true)?;
            let p = &mut self.host.panels[i];
            p.started = true;
            p.since = Instant::now();
            return Ok(true);
        }
        if !visible {
            return Ok(blocked || p.since.elapsed() < Duration::from_millis(250));
        }
        let selected = self.inline_visible(&route, &id);
        let theme = self.cinema().then_some(self.views.current.theme);
        if !selected || p.detached {
            p.keys.blur();
        }
        let p = &mut self.host.panels[i];
        if let Some(h) = p.popup {
            if !p.detached {
                let _ = h.update(cx, |_, w, _| w.remove_window());
                p.popup = None;
            } else if h.read(cx).is_err() {
                p.closing = true;
                return Ok(true);
            }
        }
        if p.view.is_none() {
            let mut tx = p
                .native
                .as_ref()
                .or(self.host.windows.as_ref())
                .ok_or(crate::tr("Нет экрана редактора"))?
                .tx
                .clone();
            tx.slot = p.windows;
            p.view = Some(ImageView {
                tx,
                width: 600,
                height: 400,
                image: None,
                bounds: Default::default(),
                held: Default::default(),
            });
        }
        let v = p.view.as_mut().unwrap();
        let mut changed = false;
        if let Some(rx) = &p.pending {
            match rx.try_recv() {
                Ok(frame) => {
                    p.pending = None;
                    match frame {
                        Frame::Image(image, width, height) => {
                            if let Some(old) = v.image.replace(image) {
                                cx.drop_image(old, None);
                            }
                            v.width = width;
                            v.height = height;
                            changed = true;
                        }
                        Frame::Empty
                            if p.since.elapsed() > Duration::from_secs(12) && v.image.is_none() =>
                        {
                            return Err(crate::tr(
                                "Плагин не показал интерфейс. Попробуйте системное окно.",
                            )
                            .into());
                        }
                        _ => (),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(crate::tr("Виртуальный экран плагина недоступен").into());
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        let fresh = v.image.is_none();
        let rect = v.bounds.get();
        let onscreen = rect.size.width == px(0.)
            || (rect.right() > px(158.) && rect.left() < px(self.dimensions.0));
        if !onscreen {
            p.keys.blur();
        }
        if (p.detached || fresh || (selected && onscreen))
            && p.pending.is_none()
            && p.last.elapsed() >= Duration::from_millis(900 / self.host.settings.fps as u64)
        {
            p.pending = Some(v.tx.capture(fresh));
            p.last = Instant::now();
        }
        if p.detached && !fresh {
            if let Some(h) = p.popup {
                if changed
                    || h.read(cx).is_ok_and(|popup| {
                        popup.rendered_keyboard != p.keys.enabled() || popup.theme != theme
                    })
                {
                    let _ = h.update(cx, |popup, _, cx| {
                        popup.frame = v.clone();
                        popup.theme = theme;
                        cx.notify()
                    });
                }
            } else if !p.opening {
                let frame = v.clone();
                let token = p.token;
                let keys = p.keys.clone();
                let owner = self.host.owner;
                p.opening = true;
                let scale = if win {
                    1.
                } else {
                    self.host.settings.scale(self.editor_scale)
                } / self.editor_scale.max(1.);
                let title = self
                    .inline_slot(&route, &id)
                    .map(slot_label)
                    .unwrap_or_default();
                let fit = scale
                    .min((self.dimensions.0 - 40.).max(200.) / frame.width as f32)
                    .min((self.dimensions.1 - 64.).max(100.) / frame.height as f32);
                let b = Bounds::centered(
                    None,
                    size(
                        px((frame.width as f32 * fit).max(190.)),
                        px(frame.height as f32 * fit + 26.),
                    ),
                    cx,
                );
                let result = cx.open_window(
                    WindowOptions {
                        titlebar: None,
                        kind: WindowKind::Floating,
                        window_decorations: Some(WindowDecorations::Client),
                        window_bounds: Some(WindowBounds::Windowed(b)),
                        ..Default::default()
                    },
                    move |w, cx| {
                        w.set_window_title(&title);
                        cx.new(|cx| {
                            let focus = cx.focus_handle();
                            focus.focus(w, cx);
                            PopupView {
                                owner,
                                token,
                                rendered_keyboard: keys.enabled(),
                                theme,
                                keys,
                                frame,
                                title,
                                focus,
                            }
                        })
                    },
                );
                cx.spawn(async move |this, cx| {
                    let opened = result.await;
                    let _ = this.update(cx, |live, cx| {
                        if let Some(panel) = live.host.panels.iter_mut().find(|p| p.token == token)
                        {
                            panel.opening = false;
                            match opened {
                                Ok(h) => panel.popup = Some(h),
                                Err(e) => {
                                    live.status = e.to_string();
                                    panel.detached = false;
                                }
                            }
                            cx.notify()
                        } else if let Ok(h) = opened {
                            let _ = h.update(cx, |_, w, _| w.remove_window());
                        }
                    });
                })
                .detach();
            }
        } else if changed {
            cx.notify();
        }
        Ok(true)
    }
}
fn slot_label(s: &Slot) -> String {
    format!("Radour · {}", s.name)
}

type Images = mpsc::Sender<(String, Arc<RenderImage>)>;
fn preview_path(uri: &str) -> Option<PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    uri.hash(&mut h);
    Some(
        directory()?
            .parent()?
            .join("previews")
            .join(format!("{:016x}.png", h.finish())),
    )
}
fn read_preview(uri: &str) -> Option<Arc<RenderImage>> {
    let path = preview_path(uri)?;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let (w, h) =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png)
            .into_dimensions()
            .ok()?;
    if w > 288 || h > 168 {
        return None;
    }
    let mut img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    for px in img.pixels_mut() {
        px.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(img)])))
}
fn cache_preview(uri: &str, frame: &RenderImage) -> Option<Arc<RenderImage>> {
    let path = preview_path(uri)?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let size = frame.size(0);
    let src = image::RgbaImage::from_raw(
        size.width.0 as u32,
        size.height.0 as u32,
        frame.as_bytes(0)?.to_vec(),
    )?;
    let mut pic = image::DynamicImage::ImageRgba8(src)
        .thumbnail(288, 168)
        .into_rgba8();
    for pixel in pic.pixels_mut() {
        pixel.0.swap(0, 2)
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent()?).ok()?;
    pic.write_to(&mut tmp, image::ImageFormat::Png).ok()?;
    tmp.persist(path).ok()?;
    read_preview(uri)
}
#[cfg(target_os = "linux")]
fn native_preview(fx: &daw_control::engine::Effect) -> Option<Arc<RenderImage>> {
    if !native_ui::available()
        || !native_ui::has_module(&fx.uri)
        || !matches!(fx.format.as_str(), "LV2" | "VST3")
    {
        return None;
    }
    let screen = Screen::connect().ok()?;
    let (pipe, mut ui) = native_ui::start_helper(
        &fx.uri,
        fx.format == "VST3",
        "Radour",
        0,
        1.,
        48000,
        Some(&screen),
    )
    .ok()?;
    let frame = (|| {
        pipe.set_nonblocking(false).ok()?;
        pipe.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        let mut data = [0u8; 256];
        let n = pipe.recv(&mut data).ok()?;
        if &data[..n] != b"ready" {
            return None;
        }
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(150));
            if let Frame::Image(pic, w, h) = screen
                .tx
                .capture(true)
                .recv_timeout(Duration::from_secs(1))
                .ok()?
                && w > 100
                && h > 48
                && pic
                    .as_bytes(0)?
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .step_by(23)
                    .any(|p| p[1] > 100)
            {
                return Some(pic);
            }
        }
        None
    })();
    let _ = pipe.set_nonblocking(true);
    let _ = pipe.send(b"quit");
    for _ in 0..12 {
        if matches!(ui.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = ui.kill();
    let _ = ui.wait();
    frame
}
fn prepare_previews(mut fx: Vec<daw_control::engine::Effect>, updates: Images) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        fx.sort_by_key(|e| {
            if e.uri.contains("calf.sourceforge") || e.uri.contains("eq10q.sourceforge") {
                0
            } else {
                1
            }
        });
        for e in fx {
            if preview_path(&e.uri).is_some_and(|p| p.is_file()) {
                continue;
            }
            #[cfg(target_os = "linux")]
            if let Some(frame) = native_preview(&e)
                && let Some(small) = cache_preview(&e.uri, &frame)
                && updates.send((e.uri, small)).is_err()
            {
                break;
            }
        }
        ACTIVE.store(false, Ordering::Release);
    });
}
impl Rack {
    pub fn read_pictures(&self, fx: &[daw_control::engine::Effect]) {
        if !self.settings.thumbnails {
            return;
        }
        let uris: Vec<_> = fx
            .iter()
            .filter(|e| !self.thumbnails.contains_key(&e.uri))
            .map(|e| e.uri.clone())
            .collect();
        if uris.is_empty() {
            return;
        }
        let updates = self.updates.clone();
        std::thread::spawn(move || {
            for uri in uris {
                if let Some(frame) = read_preview(&uri)
                    && updates.send((uri, frame)).is_err()
                {
                    break;
                }
            }
        });
    }
}
impl Live {
    pub(super) fn save_preview(&mut self, r: &str, s: &str) {
        if let Some(slot) = self.inline_slot(r, s)
            && let Some(pic) = self
                .host
                .panel(r, s)
                .and_then(|p| p.view.as_ref())
                .and_then(|v| v.image.clone())
        {
            let tx = self.host.updates.clone();
            let uri = slot.uri.clone();
            std::thread::spawn(move || {
                if let Some(small) = cache_preview(&uri, &pic) {
                    let _ = tx.send((uri, small));
                }
            });
            self.status =
                crate::tr("Миниатюра для выбора плагинов отправлена в локальный кэш").into();
        }
    }
    pub(super) fn scanned_native(&mut self, fx: Vec<daw_control::engine::Effect>) {
        if self.host.settings.thumbnails && native_ui::available() {
            prepare_previews(fx, self.host.updates.clone())
        }
    }
    pub(super) fn set_host(&mut self, update: impl FnOnce(&mut Settings)) {
        let mut next = self.host.settings.clone();
        update(&mut next);
        self.host.message = match next.save() {
            Ok(()) => {
                self.host.settings = next;
                crate::tr("Сохранено. Настройки процессов и окон применятся при открытии сессии.")
                    .into()
            }
            Err(e) => crate::i18n::message("Настройки не сохранены · {e}", &[format_args!("{e}")]),
        };
    }
    pub(super) fn host_panel(&self, cx: &Context<Self>) -> Div {
        let p = &self.host.settings;
        let c = self.colors();
        let cinema = self.cinema();
        let mut body = stack()
            .relative()
            .left(self.modal_shift.x)
            .top(self.modal_shift.y)
            .w(px(690.))
            .p_3()
            .bg(rgb(surface(BAR)))
            .when(cinema, |b| {
                b.rounded_b(px(6.)).border_1().border_color(rgb(c.edge))
            })
            .shadow_lg()
            .gap_2()
            .child(self.dialog_title(cx, crate::tr("Хост плагинов"), Live::hide_installer));
        let row = |name: &'static str| pack().child(label(name, INK).w(px(175.)).flex_none());
        let opts = [
            (
                crate::tr("Аудиопотоки Wine"),
                &[crate::tr("Авто · RT"), crate::tr("Обычные")][..],
                (!p.realtime) as usize,
            ),
            (
                crate::tr("Процессы Windows"),
                &[
                    crate::tr("Отдельно"),
                    crate::tr("По автору"),
                    crate::tr("Общая группа"),
                ][..],
                p.group as usize,
            ),
            (
                crate::tr("Окна плагинов"),
                &[crate::tr("GPUI и «Канал»"), crate::tr("Системные X11")][..],
                p.system as usize,
            ),
            (
                crate::tr("Масштаб нативных UI"),
                &[crate::tr("Системный"), "100 %", "150 %", "200 %"][..],
                p.zoom as usize,
            ),
            (
                crate::tr("Частота обновления"),
                &[crate::tr("15 кадров/с"), crate::tr("30 кадров/с")][..],
                usize::from(p.fps >= 30),
            ),
            (
                crate::tr("Миниатюры"),
                &[crate::tr("Выкл."), crate::tr("Собирать при поиске")][..],
                p.thumbnails as usize,
            ),
            (
                "ACE Reverb",
                &[crate::tr("В движке"), crate::tr("Отдельный процесс")][..],
                p.isolate_reverb as usize,
            ),
        ];
        for (i, (name, choices, n)) in opts.iter().enumerate() {
            let mut line = row(name);
            for (j, txt) in choices.iter().enumerate() {
                line = line.child(tool(
                    cx,
                    ("host-opt", i * 4 + j),
                    *txt,
                    *n == j,
                    move |v, _, cx| {
                        v.set_host(|p| match i {
                            0 => p.realtime = j == 0,
                            1 => p.group = j as u8,
                            2 => p.system = j > 0,
                            3 => p.zoom = j as u8,
                            4 => p.fps = if j == 0 { 15 } else { 30 },
                            5 => p.thumbnails = j > 0,
                            _ => p.isolate_reverb = j > 0,
                        });
                        cx.notify()
                    },
                ));
            }
            body = body.child(line);
        }
        for t in [
            crate::tr("При сбое плагина останавливается вся его группа."),
            crate::tr(
                "В окне добавления можно выделить отдельный процесс для конкретного Windows VST.",
            ),
            crate::tr(
                "В режиме «Авто» Radour запрашивает приоритет реального времени для аудиопотоков.",
            ),
            crate::tr("Миниатюры нативных плагинов создаются в отдельном процессе."),
            crate::tr(
                "Для Windows VST нажмите «Снимок» в цепочке. Снимок хранится на этом компьютере.",
            ),
        ] {
            body = body.child(label(t, MUTED).text_size(px(12.)).line_height(px(16.)))
        }
        body = body
            .child(
                label(self.host.message.clone(), GOLD)
                    .text_size(px(12.))
                    .truncate(),
            )
            .child(
                pack()
                    .child(
                        label(
                            if self.host.private() {
                                crate::tr("Окна плагинов в GPUI")
                            } else {
                                crate::tr("Окна плагинов в системе")
                            },
                            GREEN,
                        )
                        .flex_1(),
                    )
                    .child(tool(
                        cx,
                        "host-back",
                        crate::tr("Поиск и установка"),
                        false,
                        |v, _, _| v.host.details = false,
                    )),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000060))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Settings, WindowsAudio, audio_warning};

    #[test]
    fn distinguish_late_audio_from_bypassed_calls_and_current_faults() {
        let mut a = WindowsAudio::default();
        assert!(audio_warning("VST", a).is_none());
        a.late = 4;
        assert_eq!(audio_warning("VST", a).as_deref(), Some("VST поздно 4"));
        a.skipped = 2;
        assert_eq!(audio_warning("VST", a).as_deref(), Some("VST обход 2"));
        a.failed = 1;
        assert_eq!(audio_warning("VST", a).as_deref(), Some("VST сбой 1"));
        assert_eq!(audio_warning("ACE", a).as_deref(), Some("ACE сбой 1"));
    }

    #[test]
    fn isolate_unless_explicitly_grouped() {
        let missing: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.group, 0);
        assert!(!missing.isolate_reverb);
        let old: Settings =
            serde_json::from_str(r#"{"group":1,"exceptions":{"unstable":0}}"#).unwrap();
        assert_eq!(old.group, 1);
        assert_eq!(old.exceptions["unstable"], 0);
        assert_eq!(old.scale(1.25), 1.25);
        assert_eq!(Settings { zoom: 2, ..old }.scale(2.), 1.5);
    }
}
