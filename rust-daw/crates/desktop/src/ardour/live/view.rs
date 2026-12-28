// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Action, Event, State, clips};
use crate::ardour::view::paint::{clock, row, tint};
use gpui::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};

mod browser;
mod channels;
mod cinema;
mod cue_text;
mod curve_selection;
mod cycle;
mod desk;
mod dialog_style;
mod dialogs;
mod dialogue;
use dialog_style::{label, surface};
mod duplicate;
mod edit;
mod editor_policy;
mod export;
mod fader_pass;
mod fades;
mod frames;
mod fx_lane;
mod icons;
mod knobs;
mod pass_trace;
mod port_pass;
mod region_line;
mod remove;
mod review_panel;
use icons::{Icon, button as icon_btn};
mod auxiliary;
mod bindings;
mod connections;
mod control_room;
mod displays;
mod import_dialog;
mod inline;
mod inspector;
mod keyboard;
mod load;
mod locations;
mod matrix;
mod menus;
mod meter_options;
mod meterbridge;
mod meters;
mod midi_capture;
mod midi_log;
mod midi_region;
mod record_group;
mod recorder;
mod response;
pub(super) use meter_options::master_for_new;
mod fft;
mod foldback;
mod fx_waves;
pub(super) mod host;
mod host_keys;
mod insert_queue;
mod key_settings;
mod measurements;
mod mix_controls;
mod mixer;
mod music;
mod native_ui;
mod navigation;
mod order;
mod overview;
mod panels;
mod patchbay;
mod play_clock;
mod plugin_manager;
mod plugin_tags;
mod preferences;
mod review;
mod roles;
mod rulers;
mod selection;
mod session_dialog;
mod settings;
mod shell;
mod shuttle;
mod spectrum;
mod stroke;
mod timeline;
mod vca;
mod version_dialog;
mod vertical_summary;
mod waves;
mod windows_vst;
mod workspace;
mod xrun_review;
use daw_control::engine::{Slot, Strip};
use serde_json::{Value, json};
use std::time::Instant;
use workspace::*;
const SIDE: f32 = 199.;
const BLACK: u32 = 0x101010;
const LANE: u32 = 0x353535;
const GOLD: u32 = 0xe7bd66;
const INK: u32 = 0xe6e8ed;
const MUTED: u32 = 0xb9bec6;
const GREEN: u32 = 0x85d455;
const RED: u32 = 0xff4040;
const BAR: u32 = 0x3e3e3e;
enum Gesture {
    MixScene,
    Room(control_room::Knob),
    Note(Box<music::note_edit::NoteDrag>),
    MidiClip(Box<midi_region::Drag>),
    Knob(mix_controls::Motion),
    Parameter(Box<fx_lane::Motion>),
    RegionParameter(Box<region_line::Drag>),
    CurveSpan(Box<curve_selection::Sweep>),
    Inspector(inspector::Motion),
    Scrub(timeline::Scrub),
    Selection(Box<selection::SpanDrag>),
    Overview {
        scale: Scale,
        original: i64,
        grab: i64,
        x: Pixels,
        seek: bool,
    },
    ResizeSummary(Box<overview::Trim>),
    VerticalSummary(vertical_summary::Drag),
    Clip(Box<edit::Drag>),
    Flag(Box<rulers::FlagDrag>),
    Size(Edge, Point<Pixels>, Box<Layout>),
    Lane(String, f32, u16, usize, Tracks),
    AutomationHeight(String, String, f32, u16, Tracks),
    Level(mix_controls::Slide),
    Move(String, String, f32),
}
fn display_size(cx: &App) -> Option<Size<Pixels>> {
    cx.primary_display()
        // Wayland has no primary output. On a single display its bounds
        // are already expressed in logical pixels by GPUI.
        .or_else(|| {
            let mut screens = cx.displays();
            (screens.len() == 1).then(|| screens.remove(0))
        })
        .map(|d| d.visible_bounds().size)
}

pub(super) fn run(
    tx: Arc<SyncSender<Action>>,
    rx: Receiver<Event>,
    residual: u32,
    movie: Option<PathBuf>,
    montage: bool,
    studio: host::Setup,
) {
    let (frames, film) = mpsc::channel();
    if let Some(path) = movie {
        std::thread::spawn(move || {
            let result = crate::video::Video::live(&path).map_err(|e| e.to_string());
            let _ = frames.send(result);
        });
    }
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let area = display_size(cx).unwrap_or(size(px(1260.), px(776.)));
        let bounds = Bounds::centered(
            None,
            size(area.width.min(px(1920.)), area.height.min(px(1036.))),
            cx,
        );
        let view = Layout::load();
        let block_save = view.is_err();
        let mut saved = view.unwrap_or_default();
        if montage && let Some(p) = &mut saved {
            p.page = Page::Editor;
            p.ruler = true;
            p.video = true;
        }
        cx.open_window(
            WindowOptions {
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.), px(510.))),
                ..Default::default()
            },
            move |w, cx| {
                w.set_window_title(crate::tr("Radour · Запись JACK"));
                cx.new(|cx: &mut Context<Live>| {
                    let focus = cx.focus_handle();
                    focus.focus(w, cx);
                    cx.observe_window_activation(w, |v, w, cx| {
                        if !w.is_window_active() {
                            v.host.blur();
                            v.release_piano_preview();
                            v.modal_grab = None;
                            v.screen_hold = None;
                            if v.fader_pass().is_some()
                                && matches!(
                                    v.gesture,
                                    Some(
                                        Gesture::Level(_)
                                            | Gesture::Inspector(_)
                                            | Gesture::Knob(_)
                                    )
                                )
                            {
                                v.cancel_drag();
                                cx.notify();
                            }
                            if v.end_shuttle() {
                                cx.notify();
                            }
                        }
                    })
                    .detach();
                    let weak = cx.weak_entity();
                    w.on_window_should_close(cx, move |_, cx| {
                        weak.update(cx, |v, cx| {
                            cx.notify();
                            v.close()
                        })
                        .unwrap_or(true)
                    });
                    cx.spawn(async move |this, cx| {
                        let mut delay = 32;
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(delay))
                                .await;
                            if !matches!(
                                this.update(cx, |v, cx| {
                                    delay = if v.host.active() { 15 } else { 32 };
                                    v.poll(cx)
                                }),
                                Ok(true)
                            ) {
                                break;
                            }
                        }
                    })
                    .detach();
                    Live {
                        focus,
                        tx,
                        rx,
                        waves: waves::Pool::new(),
                        fx_waves: fx_waves::Cache::default(),
                        frames: frames::Frames::default(),
                        edit: edit::Editor::default(),
                        region_line: None,
                        state: None,
                        path: None,
                        input: None,
                        residual,
                        xruns: 0,
                        offline: false,
                        recorded: 0,
                        trace: waves::Capture::default(),
                        midi_preview: Default::default(),
                        input_peak: None,
                        waiting: true,
                        arming: false,
                        record_targets: Vec::new(),
                        stop_after_arm: None,
                        saving_take: SavingTake::Idle,
                        play_start: PlayStart::Idle,
                        closing: false,
                        failed: false,
                        status: crate::tr("Подготовка рабочей копии и графа JACK…").into(),
                        views: Views::default(),
                        knobs: knobs::Knobs::default(),
                        foldback: foldback::Panel::default(),
                        browser: browser::Browser::default(),
                        block_save,
                        saved,
                        camera: Camera::default(),
                        summary_bounds: Default::default(),
                        screen_hold: None,
                        play_clock: play_clock::PlayClock::default(),
                        shuttle: shuttle::Shuttle::default(),
                        display_sample: 0,
                        selected: String::new(),
                        selections: selection::History::default(),
                        folded: HashSet::new(),
                        old_images: Vec::new(),
                        displays: Default::default(),
                        seeking: None,
                        marker_after_seek: MarkerAfterSeek::default(),
                        preferences: None,
                        language_error: false,
                        manager: None,
                        chain_queue: None,
                        settings: None,
                        key_editor: bindings::Editor::default(),
                        roles: roles::Roles::default(),
                        import_dialog: None,
                        classic_header: std::env::var_os("DAWLAB_CLASSIC_UI")
                            .is_some_and(|v| v == "1"),
                        expanded_header: std::env::var_os("DAWLAB_EXPANDED_HEADER")
                            .is_some_and(|v| v == "1"),
                        installer: Default::default(),
                        modal_shift: Point::default(),
                        modal_grab: None,
                        session_dialog: None,
                        review_panel: None,
                        cue_text: None,
                        version_dialog: None,
                        native_ui: Vec::new(),
                        host: host::Rack::new(
                            studio,
                            WindowHandle::new(w.window_handle().window_id()),
                        ),
                        editor_scale: 1.,
                        observed: Vec::new(),
                        gesture: None,
                        pending_level: Default::default(),
                        adjusting: None,
                        last_pan: Instant::now(),
                        pending_curve: None,
                        pending_move: None,
                        pending_shape: None,
                        pending_midi: None,
                        ungrouping: None,
                        pending_repeat: None,
                        pending_time: None,
                        pending_section: None,
                        last_timeline: None,
                        last_zoom: None,
                        pointer: None,
                        channels: None,
                        duplicate: None,
                        removing: None,
                        export_dialog: None,
                        numeric: None,
                        menu: None,
                        menus: Default::default(),
                        menu_at: point(px(0.), px(0.)),
                        menu_sample: None,
                        wheel_remainder: 0.,
                        inspector: None,
                        other_panels: Vec::new(),
                        floating: None,
                        onset_settings: rulers::onsets::Settings::default(),
                        silence_fields: ["-60.0".into(), "1000".into(), "64".into()],
                        normal_levels: Default::default(),
                        anchors: Default::default(),
                        video: None,
                        film,
                        float: None,
                        meter_watch: Default::default(),
                        meter_history: Default::default(),
                        meterbridge: Default::default(),
                        locations: Default::default(),
                        recorder: Default::default(),
                        loads: Default::default(),
                        probe: Default::default(),
                        keys: Default::default(),
                        midi_log: Default::default(),
                        big_clock: Default::default(),
                        transport_pad: Default::default(),
                        rta: Default::default(),
                        fft: Default::default(),
                        measurements: Default::default(),
                        screens: 0,
                        factor: 1.,
                        dimensions: (0., 0.),
                        reveal_lane: std::cell::Cell::new(None),
                        scroll: ListState::new(0, ListAlignment::Top, px(48.)),
                        roll: music::Roll::default(),
                    }
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true)
    })
}
// Single local navigation intent while finishing a take. Never buffer Record.
#[derive(Default)]
enum SavingTake {
    #[default]
    Idle,
    Waiting,
    Navigate(i8),
}
impl SavingTake {
    fn defer(&mut self, step: i8) -> bool {
        if matches!(self, Self::Idle) {
            return false;
        }
        *self = Self::Navigate(step);
        true
    }
    fn cancel(&mut self) -> bool {
        if !matches!(self, Self::Navigate(_)) {
            return false;
        }
        *self = Self::Waiting;
        true
    }
    fn finish(&mut self, saved: bool) -> Option<i8> {
        match std::mem::take(self) {
            Self::Navigate(step) if saved => Some(step),
            _ => None,
        }
    }
}

// Playback can begin before GPUI receives the seek/play result. In that gap
// the displayed transport is stale. Retain one stop, never another play or arm.
#[derive(Default)]
enum PlayStart {
    #[default]
    Idle,
    Waiting,
    Stop,
}
impl PlayStart {
    fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }
    fn request_stop(&mut self) -> bool {
        if !self.active() {
            return false;
        }
        *self = Self::Stop;
        true
    }
    fn finish(&mut self) -> bool {
        matches!(std::mem::take(self), Self::Stop)
    }
}

// A double click on an empty marker ruler first issues a seek on mouse-up.
// The second press may arrive before the seek reply. Hold exactly one marker,
// scoped to that seek and session revision, without queuing transport actions.
#[derive(Default)]
struct MarkerAfterSeek(Option<(u64, Value)>);

impl MarkerAfterSeek {
    fn finish(&mut self, revision: Option<u64>, success: bool) -> Option<Value> {
        self.0
            .take()
            .and_then(|(expected, edit)| (success && revision == Some(expected)).then_some(edit))
    }
}

#[cfg(test)]
mod deferred_tests {
    use super::{MarkerAfterSeek, PlayStart, SavingTake, json};

    #[test]
    fn marker_waits_only_for_its_own_successful_seek() {
        let marker = json!({"op":"location.section","start":243360});
        for (current, ok) in [
            (Some(3), true),
            (Some(4), true),
            (None, true),
            (Some(3), false),
        ] {
            let mut pending = MarkerAfterSeek(Some((3, marker.clone())));
            assert_eq!(
                pending.finish(current, ok),
                (ok && current == Some(3)).then_some(marker.clone())
            );
            assert!(pending.finish(Some(3), true).is_none());
        }
    }

    #[test]
    fn stop_during_cue_start_is_consumed_once() {
        let mut start = PlayStart::Idle;
        assert!(!start.request_stop());
        start = PlayStart::Waiting;
        assert!(!start.finish());
        start = PlayStart::Waiting;
        assert!(start.request_stop() && start.request_stop());
        assert!(start.finish());
        assert!(!start.active() && !start.finish());
    }

    #[test]
    fn one_cue_after_acknowledged_stop_only() {
        let mut pending = SavingTake::Idle;
        assert!(!pending.defer(1));
        pending = SavingTake::Waiting;
        assert!(pending.defer(1) && pending.defer(-1));
        assert_eq!(pending.finish(true), Some(-1));
        assert_eq!(pending.finish(true), None);
        pending = SavingTake::Waiting;
        assert!(pending.defer(0));
        assert!(pending.cancel());
        assert_eq!(pending.finish(true), None);
        pending = SavingTake::Waiting;
        assert!(pending.defer(1));
        assert_eq!(pending.finish(false), None);
        assert!(!pending.defer(1));
    }
}

struct Live {
    focus: FocusHandle,
    tx: Arc<SyncSender<Action>>,
    rx: Receiver<Event>,
    waves: waves::Pool,
    fx_waves: fx_waves::Cache,
    frames: frames::Frames,
    edit: edit::Editor,
    region_line: Option<region_line::Active>,
    state: Option<Box<State>>,
    path: Option<PathBuf>,
    input: Option<String>,
    residual: u32,
    xruns: u32,
    offline: bool,
    recorded: u32,
    trace: waves::Capture,
    midi_preview: midi_capture::Preview,
    input_peak: Option<f32>,
    waiting: bool,
    arming: bool,
    record_targets: Vec<String>,
    stop_after_arm: Option<Action>,
    saving_take: SavingTake,
    play_start: PlayStart,
    closing: bool,
    failed: bool,
    status: String,
    views: Views,
    knobs: knobs::Knobs,
    foldback: foldback::Panel,
    browser: browser::Browser,
    block_save: bool,
    saved: Option<Layout>,
    camera: Camera,
    summary_bounds: std::rc::Rc<std::cell::Cell<Option<[f32; 4]>>>,
    screen_hold: Option<(bool, std::time::Instant)>,
    play_clock: play_clock::PlayClock,
    shuttle: shuttle::Shuttle,
    display_sample: i64,
    selected: String,
    selections: selection::History,
    folded: HashSet<String>,
    old_images: Vec<Arc<RenderImage>>,
    displays: displays::Displays,
    seeking: Option<i64>,
    marker_after_seek: MarkerAfterSeek,
    preferences: Option<usize>,
    language_error: bool,
    manager: Option<plugin_manager::Manager>,
    chain_queue: Option<insert_queue::Queue>,
    settings: Option<settings::Settings>,
    key_editor: bindings::Editor,
    roles: roles::Roles,
    import_dialog: Option<import_dialog::Dialog>,
    installer: windows_vst::Installer,
    classic_header: bool,
    expanded_header: bool,
    modal_shift: Point<Pixels>,
    modal_grab: Option<(Point<Pixels>, Point<Pixels>, Bounds<Pixels>)>,
    session_dialog: Option<session_dialog::Dialog>,
    review_panel: Option<review_panel::Panel>,
    cue_text: Option<cue_text::Dialog>,
    version_dialog: Option<version_dialog::Dialog>,
    native_ui: Vec<native_ui::Editor>,
    host: host::Rack,
    editor_scale: f32,
    observed: Vec<(String, String, bool)>,
    gesture: Option<Gesture>,
    pending_level: super::Audition,
    adjusting: Option<u64>,
    last_pan: Instant,
    pending_curve: Option<curve_selection::Selection>,
    pending_move: Option<edit::Target>,
    pending_shape: Option<edit::Target>,
    pending_midi: Option<midi_region::Preview>,
    ungrouping: Option<Vec<String>>,
    pending_repeat: Option<(String, edit::Editor)>,
    pending_time: Option<Vec<(i64, i64)>>,
    pending_section: Option<((i64, i64), Option<i64>)>,
    last_timeline: Option<Scale>,
    last_zoom: Option<navigation::Snapshot>,
    pointer: Option<Point<Pixels>>,
    channels: Option<channels::Dialog>,
    duplicate: Option<duplicate::Dialog>,
    removing: Option<remove::Dialog>,
    export_dialog: Option<export::Dialog>,
    numeric: Option<mix_controls::Entry>,
    menu: Option<usize>,
    menus: menus::Navigation,
    menu_at: Point<Pixels>,
    menu_sample: Option<i64>,
    wheel_remainder: f32,
    inspector: Option<inspector::Panel>,
    other_panels: Vec<inspector::Panel>,
    floating: Option<rulers::Floating>,
    onset_settings: rulers::onsets::Settings,
    silence_fields: [String; 3],
    normal_levels: rulers::normalize::Levels,
    anchors: rulers::Anchors,
    video: Option<crate::video::Video>,
    film: Receiver<Result<crate::video::Video, String>>,
    float: Option<WindowHandle<panels::Monitor>>,
    meter_watch: meter_options::Watch,
    meter_history: meters::Holds,
    meterbridge: auxiliary::Panel<meterbridge::Bridge>,
    locations: auxiliary::Panel<locations::Locations>,
    recorder: recorder::Inputs,
    loads: load::Monitor,
    probe: response::Probe,
    keys: keyboard::Player,
    midi_log: midi_log::Journal,
    big_clock: auxiliary::Panel<desk::ClockWindow>,
    transport_pad: auxiliary::Panel<desk::TransportWindow>,
    rta: spectrum::Analyzer,
    fft: fft::Comparison,
    measurements: measurements::Measurements,
    screens: usize,
    factor: f32,
    dimensions: (f32, f32),
    reveal_lane: std::cell::Cell<Option<String>>,
    scroll: ListState,
    roll: music::Roll,
}
fn btn(
    cx: &Context<Live>,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    on: bool,
    f: impl Fn(&mut Live, &mut Window, &mut Context<Live>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(27.))
        .px_2()
        .rounded_sm()
        .border_1()
        .border_color(rgb(0x17181a))
        .bg(if on {
            shade(0x488b43, 0x356b39)
        } else {
            shade(0x585656, 0x3c3a3a)
        })
        .text_color(rgb(INK))
        .cursor_pointer()
        // Keep the control's own state color visible under the pointer.
        .when_some(dialog_style::current(), |b, c| {
            b.bg(rgb(if on { c.hot() } else { c.button }))
                .text_color(rgb(if on { c.accent } else { c.text }))
                .border_color(rgb(if on { c.accent } else { c.edge }))
        })
        .hover(move |b| b.border_color(dialog_style::accent(if on { 0xa2ca98 } else { 0x9ea5ae })))
        .on_click(cx.listener(move |v, _, w, cx| {
            v.focus.focus(w, cx);
            f(v, w, cx);
            cx.notify()
        }))
        // Long localized captions must stay inside fixed-width transport buttons.
        .overflow_hidden()
        .child(div().min_w_0().truncate().child(text.into()))
}

fn monitor_input_initial() -> &'static str {
    if crate::i18n::code() == "ru" {
        "В"
    } else {
        "I"
    }
}

impl Live {
    fn queue_level(&self, revision: u64, edit: serde_json::Value) {
        let mut pending = self.pending_level.lock().unwrap();
        let wake = pending.is_none();
        *pending = Some((revision, edit));
        if wake
            && self
                .tx
                .try_send(Action::Sample(self.pending_level.clone()))
                .is_err()
        {
            *pending = None;
        }
    }
    fn cancel_level(&mut self) {
        #[cfg(target_os = "linux")]
        for editor in &mut self.native_ui {
            editor.cancel()
        }
        if let Some(rev) = self.adjusting.take() {
            self.queue_level(rev, serde_json::Value::Null);
        }
    }
    fn audition(&mut self, cmd: Action, finish: bool) {
        let Some(s) = self.state.as_ref() else { return };
        if self.failed || self.waiting || self.closing || self.offline || s.punch.is_some() {
            self.cancel_level();
            return;
        }
        let Action::Console(edit) = cmd else { return };
        let revision = *self.adjusting.get_or_insert(s.snap.version.revision);
        if finish {
            self.adjusting = None;
            self.send(Action::Release(revision, edit));
        } else {
            self.queue_level(revision, edit);
        }
    }
    fn send(&mut self, cmd: Action) {
        if self.fader_pass().is_some()
            && let Action::Console(ref a) = cmd
            && self.strip_click(a)
        {
            return;
        }
        if self.fader_pass().is_some()
            && !matches!(&cmd, Action::Stop | Action::Play(false) | Action::Close)
            && !matches!(&cmd,Action::Control(v) if v["op"]=="automation.pass_end")
        {
            self.status =
                crate::tr("Идёт запись автоматизации  ·  пробел завершает, Esc отменяет").into();
            return;
        }
        if let Action::Step(step) = cmd
            && self.saving_take.defer(step)
        {
            self.status =
                crate::tr("Перейду к реплике после сохранения дубля · Esc отменяет переход").into();
            return;
        }
        if matches!(cmd, Action::Stop | Action::AbortCapture) && self.saving_take.cancel() {
            self.status = crate::tr("Переход отменён · сохраняю дубль").into();
            return;
        }
        if matches!(cmd, Action::Stop | Action::Play(false)) && self.play_start.request_stop() {
            self.status = crate::tr("Остановлю воспроизведение сразу после запуска").into();
            return;
        }
        if self.arming && matches!(cmd, Action::Stop | Action::AbortCapture) {
            if self.stop_after_arm.is_none() {
                self.stop_after_arm = Some(cmd);
            }
            self.status = crate::tr("Остановлю запись сразу после подготовки дорожки").into();
            return;
        }
        if self.state.as_ref().is_some_and(|s| s.punch.is_some())
            && !matches!(cmd, Action::Stop | Action::AbortCapture)
        {
            self.status = crate::tr("Идёт запись. Сначала остановите её пробелом").into();
            return;
        }
        if self.failed
            || self.waiting
            || self.closing
            || (self.offline && !matches!(cmd, Action::Close | Action::Restart))
        {
            return;
        }
        if matches!(cmd, Action::Stop | Action::AbortCapture)
            && self.state.as_ref().is_some_and(|s| s.midi_take.is_some())
        {
            self.keys.release_all(false);
            self.keys.send(&self.tx);
        }
        let arm = matches!(cmd, Action::Record(..));
        if let Action::Console(a) | Action::Release(_, a) = &cmd
            && matches!(
                a["op"].as_str(),
                Some("console.parameter" | "console.value" | "console.values")
            )
            && let (Some(route), Some(slot), Some(index)) = (
                a["route"].as_str(),
                a["slot"].as_str(),
                a["index"].as_u64().or_else(|| a["indices"][0].as_u64()),
            )
        {
            self.reveal_parameter(route, slot, index as u32, false);
        } else if let Action::Console(a) | Action::Release(_, a) = &cmd
            && let Some(route) = a["route"].as_str()
            && let Some(strip) = self
                .state
                .as_ref()
                .and_then(|s| s.music.console.iter().find(|r| r.id == route))
            && let Some(index) = match a["op"].as_str() {
                Some("console.send_gain" | "console.gain") => Some(0),
                Some("console.trim") => Some(1),
                Some("console.mute") => Some(2),
                Some("console.pan") => Some(3),
                Some("console.width") => Some(4),
                _ => None,
            }
            && let Some(slot) = strip.slots.iter().find(|s| {
                if a["op"] == "console.send_gain" {
                    a["slot"] == s.id
                } else {
                    s.kind == "fader"
                }
            })
            && slot
                .controls
                .iter()
                .any(|c| c.index == index && c.automation.is_some())
        {
            let sid = slot.id.clone();
            self.reveal_parameter(route, &sid, index, false);
        }
        let section = if let Action::Music(a) = &cmd
            && a["op"] == "arrangement.edit"
        {
            self.edit.selection.timeline.map(|span| {
                (
                    span,
                    if a["mode"] == "delete" {
                        None
                    } else {
                        a["at"].as_i64()
                    },
                )
            })
        } else {
            None
        };
        let time_edit = matches!(&cmd,Action::Clip(a) if a["op"]=="clip.time");
        let consumed = if let Action::Console(data) = &cmd
            && data["op"] == "console.curve_splice"
            && matches!(data["mode"].as_str(), Some("cut" | "delete"))
        {
            self.edit
                .curve
                .as_ref()
                .filter(|c| {
                    data["route"] == c.route
                        && data["slot"] == c.key.slot
                        && data["index"] == c.key.index
                })
                .cloned()
        } else {
            None
        };
        let seek = match &cmd {
            Action::Seek(t) => Some(*t),
            _ => None,
        };
        let stopping =
            matches!(cmd, Action::Stop) && self.state.as_ref().is_some_and(|s| s.punch.is_some());
        let starts = matches!(cmd, Action::Play(true))
            || matches!(cmd, Action::Cue(_) | Action::Step(_))
                && self
                    .state
                    .as_ref()
                    .is_some_and(|s| s.snap.session.transport.auto_play);
        if self.tx.try_send(cmd).is_ok() {
            if starts {
                self.play_start = PlayStart::Waiting;
            }
            if stopping {
                self.saving_take = SavingTake::Waiting;
                self.status = crate::tr("Сохраняю дубль…").into();
            }
            self.seeking = seek;
            if seek.is_some() {
                self.play_clock = play_clock::PlayClock::default();
            }
            self.pending_curve = consumed;
            self.pending_section = section;
            if time_edit {
                self.pending_time = Some(self.edit.spans());
            }
            if arm {
                self.arming = true;
                self.status = crate::tr("Подготовка входа и дорожки…").into();
            }
            self.waiting = true;
        }
    }
    fn close(&mut self) -> bool {
        if self.failed {
            return true;
        }
        if self.waiting || self.closing {
            return false;
        }
        if self.state.as_ref().is_some_and(|s| s.punch.is_some()) {
            self.status = crate::tr("Идёт запись. Нажмите пробел, чтобы сохранить дубль").into();
            return false;
        }
        self.send(Action::Close);
        self.closing = true;
        self.status = crate::tr("Проверяю рабочую копию в отдельном процессе libardour…").into();
        false
    }
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_shuttle();
        self.sync_meter_options();
        self.keys.sync(
            cx,
            self.state.as_deref(),
            self.closing || self.failed,
            &self.tx,
        );
        if self.poll_steps() {
            cx.notify();
        }
        self.midi_log.sync(
            cx,
            self.state.as_deref(),
            self.closing || self.failed,
            &self.tx,
        );
        self.recorder.sync(
            self.views.current.page == Page::Recorder
                && !self.closing
                && !self.failed
                && !self.offline
                && self
                    .state
                    .as_ref()
                    .is_some_and(|s| !s.snap.session.transport.exporting()),
            &self.tx,
        );
        self.sync_response();
        self.loads.sync(
            cx,
            self.state.as_deref(),
            self.closing || self.failed,
            &self.tx,
        );
        self.locations
            .sync(cx, self.state.as_deref(), self.closing || self.failed);
        self.big_clock
            .sync(cx, self.state.as_deref(), self.closing || self.failed);
        self.transport_pad
            .sync(cx, self.state.as_deref(), self.closing || self.failed);
        self.meterbridge
            .sync(cx, self.state.as_deref(), self.closing || self.failed);
        self.measurements
            .sync(cx, self.state.as_deref(), self.closing || self.failed);
        self.fft
            .sync(cx, self.state.as_deref(), self.closing || self.failed);
        self.rta.sync(
            cx,
            self.state.as_deref(),
            self.closing || self.failed,
            &self.tx,
        );
        #[cfg(target_os = "linux")]
        self.poll_native(cx);
        self.poll_rack(cx);
        let inspector = self
            .other_panels
            .iter()
            .chain(self.inspector.iter())
            .filter_map(|panel| {
                let (r, fx) = panel.instance(self.state.as_ref()?)?;
                (!fx.meters.is_empty()).then_some((r.id.as_str(), fx.id.as_str(), false))
            });
        let targets = self
            .native_ui
            .iter()
            .filter(|e| !e.target().0.starts_with("region:"))
            .map(|e| {
                let (r, s) = e.target();
                (r, s, e.graphs_active())
            })
            .chain(inspector);
        if !self.offline
            && !targets.clone().eq(self
                .observed
                .iter()
                .map(|(r, s, g)| (r.as_str(), s.as_str(), *g)))
        {
            let request: Vec<_> = targets
                .map(|(r, s, g)| (r.to_owned(), s.to_owned(), g))
                .collect();
            if self.tx.try_send(Action::Observe(request.clone())).is_ok() {
                self.observed = request;
            }
        }
        if let Some(window) = self.float
            && window.read(cx).is_err()
        {
            self.float = None;
            self.status = crate::tr("Видео возвращено в редактор").into();
            cx.notify();
        }
        if let Ok(result) = self.film.try_recv() {
            match result {
                Ok(video) => self.video = Some(video),
                Err(e) => self.status = crate::i18n::message("Видео · {e}", &[format_args!("{e}")]),
            }
            cx.notify();
        }
        if self.poll_silence()
            || self.poll_onsets()
            || self.poll_properties()
            || self.poll_region_line()
        {
            cx.notify();
        }
        self.poll_fx_waves();
        if !self.closing
            && !self.failed
            && !self.offline
            && !self.waiting
            && self.gesture.is_none()
            && let Some(s) = self.state.as_deref()
        {
            self.displays.poll(s, &self.tx);
        }
        if self.waves.poll() {
            cx.notify();
        }
        loop {
            let event = match self.rx.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Event::Failed(crate::tr("Хост недоступен. Проверьте копию").into())
                }
                Err(mpsc::TryRecvError::Empty) => return true,
            };
            let take_saved = matches!(event, Event::TakeSaved(_));
            match event {
                Event::Workspace((op, args, reply)) => {
                    if op == "workspace.status" {
                        self.screens = cx.displays().len();
                    }
                    let result = if op == "workspace.dialog" {
                        self.set_dialog(&args, cx)
                    } else {
                        self.workspace(&op, args)
                    };
                    let _ = reply.send(result);
                    // Polling from Lua/MCP must not schedule an editor frame.
                    // Actual changes (including pending waveform and meter
                    // updates) invalidate the view through their own events.
                    if matches!(op.as_str(), "workspace.status" | "workspace.review") {
                        continue;
                    }
                }
                Event::Copy(file) => self.path = Some(file),
                Event::Displays(revision, tiles) => {
                    let valid = self
                        .state
                        .as_ref()
                        .is_some_and(|s| s.snap.version.revision == revision);
                    if self
                        .displays
                        .accept(if valid { tiles } else { vec![] }, &mut self.old_images)
                    {
                        cx.notify();
                    }
                }
                Event::State(state) => {
                    self.roll.after_notes(&state);
                    self.play_clock = play_clock::PlayClock::default();
                    if state.punch.is_none()
                        || self.state.as_ref().is_none_or(|s| s.punch.is_none())
                    {
                        self.trace = waves::Capture::default();
                        self.midi_preview = Default::default();
                    }
                    if let Some(applied) = self.pending_curve.take()
                        && let Some(current) = self.edit.curve.as_mut()
                        && *current == applied
                    {
                        current.span = None;
                    }
                    if let Some(((a, b), dest)) = self.pending_section.take()
                        && self.edit.selection.timeline == Some((a, b))
                        && self
                            .state
                            .as_ref()
                            .is_some_and(|s| s.snap.version.revision != state.snap.version.revision)
                    {
                        let old = (self.selected.clone(), self.edit.clone());
                        self.edit.clear();
                        if let Some(to) = dest {
                            let at = state
                                .music
                                .markers
                                .iter()
                                .filter(|m| m.kind == daw_control::engine::MarkerKind::Section)
                                .map(|m| m.frame)
                                .min_by_key(|x| x.abs_diff(to))
                                .unwrap_or(to);
                            let end = (at + b - a).min(state.snap.session.end);
                            if at < end {
                                self.edit.selection.timeline = Some((at, end))
                            }
                        }
                        self.selection_checkpoint(old);
                    }
                    if let Some(previous) = self.pending_repeat.take() {
                        self.accept_repeat(previous, &state);
                    }
                    if let Some(ids) = self.ungrouping.take()
                        && ids == self.edit.objects()
                        && ids
                            .iter()
                            .all(|id| state.shapes.get(id).is_some_and(|h| h.rgroup == 1))
                    {
                        let _ = self.select_lanes("clear");
                    }
                    self.pending_shape = None;
                    if let Some(next) = self.pending_midi.take() {
                        next.accept(self, &state);
                    }
                    if self.active_midi().is_some() {
                        self.edit.update(&state);
                    }
                    if let Some(target) = self.pending_move.take() {
                        target.accept(self, &state);
                    }
                    if let Some(data) = &state.film
                        && !self
                            .state
                            .as_ref()
                            .and_then(|s| s.film.as_ref())
                            .is_some_and(|old| Arc::ptr_eq(old, data))
                    {
                        let path =
                            super::film::document(&state.model.file, data["key"].as_str().unwrap());
                        if let Some(old) = self.video.take() {
                            self.old_images.extend(old.retired());
                        }
                        let cuts = data["video"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter_map(|c| c["end"].as_i64())
                            .collect();
                        let (tx, rx) = mpsc::channel();
                        self.film = rx;
                        std::thread::spawn(move || {
                            let _ = tx.send(
                                crate::video::Video::live(&path)
                                    .map(|mut v| {
                                        v.cuts = cuts;
                                        v
                                    })
                                    .map_err(|e| e.to_string()),
                            );
                        });
                    }
                    if let Some(old) = self.state.as_ref()
                        && !Arc::ptr_eq(&old.inline, &state.inline)
                    {
                        self.displays.reset(&mut self.old_images);
                        self.old_images
                            .extend(old.inline.values().map(|(img, _)| img.clone()));
                    }
                    if self.state.as_ref().is_none_or(|s| {
                        !Arc::ptr_eq(&s.model, &state.model)
                            || !Arc::ptr_eq(&s.shapes, &state.shapes)
                    }) {
                        if let Some(spans) = self.pending_time.take()
                            && spans == self.edit.spans()
                            && self.state.as_ref().is_some_and(|s| {
                                s.snap.version.revision != state.snap.version.revision
                            })
                        {
                            let _ = self.select_lanes("clear");
                        }
                        self.edit.update(&state);
                        self.waves.invalidate(
                            self.state
                                .as_ref()
                                .is_none_or(|s| s.model.file != state.model.file),
                        );
                    }
                    if self.state.is_none() {
                        self.input = state.ports.inputs.first().cloned();
                    }
                    if self
                        .input
                        .as_ref()
                        .is_some_and(|p| !state.ports.inputs.contains(p))
                    {
                        self.input = None;
                    }
                    if self.selected.is_empty() {
                        self.load_view(&state);
                    }
                    self.anchors.refresh(self.state.as_deref(), &state);
                    self.other_panels.retain(|p| p.instance(&state).is_some());
                    if self
                        .inspector
                        .as_ref()
                        .is_some_and(|p| p.instance(&state).is_none())
                    {
                        self.inspector = self.other_panels.pop();
                    }
                    if state.punch.is_none() && !self.arming {
                        // Keep an explicitly selected Record Safe destination. A blocked take
                        // must never silently become recording onto a different or new track.
                        self.record_targets
                            .retain(|id| state.music.console.iter().any(|r| r.id == *id));
                    }
                    if !self.selected.is_empty()
                        && !state.music.console.iter().any(|r| r.id == self.selected)
                    {
                        self.selected = state
                            .music
                            .console
                            .first()
                            .map_or_else(String::new, |r| r.id.clone());
                        self.edit.clear();
                    }
                    if let Some(old) = self.state.as_ref()
                        && state.music.console.len() > old.music.console.len()
                        && old.punch.is_none()
                    {
                        let existing: HashSet<_> =
                            old.music.console.iter().map(|r| &r.id).collect();
                        let new: Vec<_> = state
                            .music
                            .console
                            .iter()
                            .filter(|r| !existing.contains(&r.id))
                            .map(|r| r.id.clone())
                            .collect();
                        if let Some(id) = new.first() {
                            self.selected = id.clone();
                            self.edit.set_intervals(new, vec![], 0);
                            let ids = self.lane_ids(&state);
                            self.scroll.reset(ids.len());
                            if let Some(i) = ids.iter().position(|id| *id == self.selected) {
                                self.scroll.scroll_to_reveal_item(i);
                            }
                        }
                    }
                    if self.state.as_ref().is_some_and(|old| {
                        !Arc::ptr_eq(&old.music, &state.music)
                            && state.music.console.len() == old.music.console.len()
                            && state
                                .music
                                .console
                                .iter()
                                .zip(&old.music.console)
                                .any(|(a, b)| a.id != b.id)
                    }) {
                        // A GPUI list caches measurements by index. The heights,
                        // selection and automation lanes belong to the route ID.
                        self.scroll.remeasure();
                        if let Some(i) = self
                            .lane_ids(&state)
                            .iter()
                            .position(|id| *id == self.selected)
                            && i < self.scroll.item_count()
                        {
                            self.scroll.scroll_to_reveal_item(i);
                        }
                    }
                    let switched = self.path.as_ref().is_some_and(|p| p != &state.model.file);
                    if switched {
                        self.path = Some(state.model.file.clone());
                    }
                    if switched {
                        self.knobs = knobs::Knobs::default();
                    } else {
                        self.update_touches(&state);
                    }
                    self.knobs
                        .trails
                        .update(&state.snap.session.transport, Some(&state));
                    if let Some(mut grid) = self.connection_grid()
                        && let Some(previous) = &self.state
                        && grid.follow(previous, &state)
                    {
                        self.connections(Some(grid));
                    }
                    self.state = Some(state);
                    if switched {
                        self.save_tracks();
                    }
                    self.offline = false;
                }
                Event::Offline(message) => {
                    self.marker_after_seek = MarkerAfterSeek::default();
                    self.region_line = None;
                    self.observed.clear();
                    self.displays.reset(&mut self.old_images);
                    self.native_ui.clear();
                    self.inspector = None;
                    self.other_panels.clear();
                    self.seeking = None;
                    self.pending_curve = None;
                    self.pending_repeat = None;
                    self.pending_section = None;
                    self.pending_time = None;
                    self.pending_move = None;
                    self.pending_shape = None;
                    self.pending_midi = None;
                    self.roll.clear_pending();
                    self.ungrouping = None;
                    if let Some(s) = self.state.as_ref() {
                        self.old_images
                            .extend(s.inline.values().map(|(img, _)| img.clone()));
                    }
                    self.export_dialog = None;
                    self.review_panel = None;
                    self.cue_text = None;
                    self.version_dialog = None;
                    self.session_dialog = None;
                    self.import_dialog = None;
                    self.chain_queue = None;
                    self.manager = None;
                    self.state = None;
                    self.waiting = false;
                    self.closing = false;
                    self.offline = true;
                    self.arming = false;
                    self.stop_after_arm = None;
                    self.play_start = PlayStart::Idle;
                    self.saving_take = SavingTake::Idle;
                    self.input = None;
                    self.status = message;
                }
                Event::PianoKeyError(message) => {
                    self.status = message.into();
                    cx.notify();
                }
                Event::KeyError => {
                    self.keys.failed();
                    self.status = crate::tr("Виртуальная клавиатура недоступна").into();
                    cx.notify();
                }
                Event::Midnam(token, reply) => {
                    if self.receive_midnam(token, reply) {
                        cx.notify()
                    }
                }
                Event::Trace(token, reply) => {
                    if self.midi_log.receive(token, reply) {
                        cx.notify()
                    }
                }
                Event::Inputs(reply) => {
                    if self.recorder.receive(reply) {
                        cx.notify()
                    }
                }
                Event::Response(token, reply) => {
                    if self.probe.receive(token, reply) {
                        cx.notify();
                    }
                }
                Event::Load(reply) => {
                    if self.loads.receive(reply) {
                        cx.notify()
                    }
                }
                Event::MeterOptions(applied) => {
                    self.meter_watch.pending = false;
                    self.meter_watch.failed = !applied;
                    if !applied {
                        self.status = crate::tr("Движок не принял настройки индикаторов").into();
                    }
                    cx.notify();
                }
                Event::FxWave(reply) => {
                    self.fx_waves.accept(reply, self.state.as_deref());
                    cx.notify();
                }
                Event::SpectrumError(token) => {
                    self.rta.failed(token);
                    cx.notify();
                }
                Event::Meter(levels, observed_at) => {
                    if self.host.audio != levels.windows_audio
                        || self.host.native_audio != levels.native_audio
                    {
                        self.host.audio = levels.windows_audio;
                        self.host.native_audio = levels.native_audio;
                        cx.notify();
                    }
                    if let Some(frame) = levels.spectrum_trace
                        && self.rta.receive(frame)
                    {
                        cx.notify();
                    }
                    for data in levels.editors.iter().chain(levels.editor.as_deref()) {
                        #[cfg(target_os = "linux")]
                        if let Some(editor) = self
                            .native_ui
                            .iter_mut()
                            .find(|e| e.target() == (data.route.as_str(), data.slot.as_str()))
                        {
                            editor.meters(data);
                        }
                        if self
                            .other_panels
                            .iter_mut()
                            .chain(self.inspector.iter_mut())
                            .any(|panel| panel.meters(data))
                        {
                            cx.notify();
                        }
                    }
                    self.recorded = levels.transport.capture_xruns;
                    self.input_peak = levels.input_peak_db;
                    let t = levels.transport;
                    self.knobs.trails.update(&t, self.state.as_deref());
                    if let Some(pass) = t.fader_pass() {
                        self.follow_pass(pass);
                    }
                    let x = t.xruns;
                    if self.state.as_ref().is_some_and(|s| s.midi_take.is_some()) {
                        self.midi_preview.append(
                            t.analysis.as_ref().map_or(0, |a| a.pass),
                            levels.midi_preview,
                        );
                    }
                    if (levels.trace.is_some() || !levels.trace_channels.is_empty())
                        && self.state.as_ref().is_some_and(|s| s.punch.is_some())
                    {
                        self.trace
                            .append_channels(levels.trace, levels.trace_channels);
                    }
                    if let Some(s) = self.state.as_mut() {
                        if self.meter_history.update(
                            self.views.current.metering,
                            s,
                            &t,
                            observed_at,
                        ) {
                            cx.notify();
                        }
                        if t.rolling
                            && !t.adjusting
                            && !t.exporting()
                            && self.xruns == x
                            && self.seeking.is_none()
                            && !t.analysis.as_ref().is_some_and(|a| a.range_play)
                        {
                            self.play_clock.report(
                                observed_at,
                                t.sample,
                                s.snap.session.rate,
                                s.snap.session.block_size,
                                t.analysis.as_ref().map_or(1., |a| a.speed),
                            );
                        } else {
                            self.play_clock = play_clock::PlayClock::default();
                        }
                        let last = &s.snap.session.transport;
                        if !t.rolling
                            && !last.rolling
                            && !t.record_enabled
                            && !t.adjusting
                            && !last.adjusting
                            && !last.exporting()
                            && !t.exporting()
                            && last.stopped == t.stopped
                            && last.sample == t.sample
                            && last.master_peak_db == t.master_peak_db
                            && last
                                .analysis
                                .as_ref()
                                .map(|a| (&a.maxima, &a.channels, &a.indicators, &a.midi_activity))
                                == t.analysis.as_ref().map(|a| {
                                    (&a.maxima, &a.channels, &a.indicators, &a.midi_activity)
                                })
                            && self.xruns == x
                        {
                            continue;
                        }
                        s.snap.session.transport = t;
                        self.xruns = x;
                    }
                }
                Event::Preset(edit) => {
                    for panel in self
                        .other_panels
                        .iter_mut()
                        .chain(self.inspector.iter_mut())
                    {
                        panel.accept_preset(&edit);
                    }
                }
                Event::Done(msg) | Event::TakeSaved(msg) => {
                    let marker = self.marker_after_seek.finish(
                        self.state.as_ref().map(|s| s.snap.version.revision),
                        self.seeking.is_some() && msg.is_empty() && !take_saved,
                    );
                    let step = self.saving_take.finish(take_saved);
                    self.finish_cue_text(&msg);
                    self.finish_queue(&msg);
                    if let Some(line) = self.region_line.as_mut() {
                        line.preview = None;
                    }
                    self.seeking = None;
                    self.pending_curve = None;
                    self.pending_repeat = None;
                    self.pending_section = None;
                    self.pending_time = None;
                    self.pending_move = None;
                    self.pending_shape = None;
                    self.pending_midi = None;
                    self.ungrouping = None;
                    self.waiting = false;
                    self.arming = false;
                    if self.play_start.finish()
                        && !self.closing
                        && !self.offline
                        && self
                            .state
                            .as_ref()
                            .is_some_and(|s| s.punch.is_none() && !s.snap.session.transport.stopped)
                    {
                        self.send(Action::Stop);
                        continue;
                    }
                    if let Some(cmd) = self.stop_after_arm.take()
                        && self.state.as_ref().is_some_and(|s| s.punch.is_some())
                    {
                        self.send(cmd);
                        continue;
                    }
                    if !msg.is_empty() {
                        self.status = msg;
                    }
                    if let Some(step) = step
                        && !self.closing
                        && !self.offline
                    {
                        self.send(Action::Step(step));
                    } else if let Some(edit) = marker {
                        self.send(Action::Music(edit));
                    }
                }
                Event::Verified => {
                    cx.quit();
                    return false;
                }
                Event::Failed(msg) => {
                    self.marker_after_seek = MarkerAfterSeek::default();
                    self.saving_take = SavingTake::Idle;
                    self.play_start = PlayStart::Idle;
                    self.failed = true;
                    self.state = None;
                    self.status = if msg.contains("missing_vst") {
                        crate::tr("Нет VST в каталоге. Для Windows VST откройте пустую сессию → Сессия → Плагины и Windows VST… → Найти всё → Активировать профиль").into()
                    } else if msg.contains("unsupported_processor") {
                        crate::tr("Есть неподдерживаемые плагины. Для этой сессии используйте --box или --overdub --bwf").into()
                    } else if msg.contains("record_armed") || msg.contains("unsafe_transport") {
                        crate::tr("Отключите готовность к записи и внешнюю синхронизацию, сохраните и закройте сессию в Ardour").into()
                    } else if msg.contains("rate_mismatch") {
                        crate::tr("Частота JACK отличается от частоты сессии. Проверьте настройки сервера")
                            .into()
                    } else if msg.contains("no_output") || msg.contains("jack,") {
                        crate::tr("Нет стереовыхода JACK. Проверьте PipeWire и соединения").into()
                    } else {
                        crate::i18n::message(
                            "Проверьте рабочую копию   ·   {msg}",
                            &[format_args!("{msg}")],
                        )
                    };
                    cx.notify();
                    return false;
                }
            }
            cx.notify();
        }
    }
    fn select_input(&mut self) {
        if let Some(s) = &self.state
            && s.punch.is_none()
        {
            let inputs = &s.ports.inputs;
            if inputs.is_empty() {
                self.send(Action::Ports);
                return;
            }
            let i = inputs
                .iter()
                .position(|p| Some(p) == self.input.as_ref())
                .map_or(0, |x| (x + 1) % inputs.len());
            self.input = Some(inputs[i].clone());
            self.status =
                crate::i18n::message("Вход записи   ·   {}", &[format_args!("{}", inputs[i])]);
        }
    }
    fn select_output(&mut self) {
        if let Some(s) = &self.state {
            let p = &s.ports;
            if p.pairs.is_empty() {
                self.send(Action::Ports);
                return;
            }
            let next = p
                .pairs
                .iter()
                .position(|v| v == &p.active_output)
                .map_or(0, |i| (i + 1) % p.pairs.len());
            self.send(Action::Output(p.pairs[next].clone()));
        }
    }
    fn toggle(&mut self) {
        if self.arming || self.play_start.active() {
            self.send(Action::Stop);
            return;
        }
        if let Some(s) = &self.state {
            self.send(if s.punch.is_some() || s.snap.session.transport.rolling {
                Action::Stop
            } else {
                Action::Play(true)
            })
        }
    }
    fn record(&mut self) {
        let loops = self
            .state
            .as_ref()
            .and_then(|s| s.snap.session.transport.analysis.as_ref())
            .is_some_and(|a| a.loop_play);
        self.start_capture(loops)
    }
    fn start_capture(&mut self, loops: bool) {
        self.capture_with_lead(loops, None);
    }
    fn capture_with_lead(&mut self, loops: bool, lead: Option<&'static str>) {
        if self.arming || self.state.as_ref().is_some_and(|s| s.punch.is_some()) {
            self.send(Action::Stop);
        } else if let Some(mut port) = self
            .record_targets
            .first()
            .and_then(|id| {
                self.state
                    .as_ref()?
                    .music
                    .console
                    .iter()
                    .find(|r| r.id == *id)
            })
            .and_then(|r| {
                if r.midi_track {
                    Some("@MIDI".to_owned())
                } else if r.inputs == 1 && r.external_in.len() == 1 {
                    Some(format!(
                        "@CHANNELS:{}",
                        serde_json::json!([r.external_in[0].1])
                    ))
                } else if r.inputs > 1 {
                    Some(format!(
                        "@CHANNELS:{}",
                        serde_json::json!(mixer::take_ports(r))
                    ))
                } else {
                    None
                }
            })
            .or_else(|| (self.record_targets.len() > 1).then(String::new))
            .or_else(|| self.input.clone())
        {
            let mut group = Vec::new();
            if self.record_targets.len() > 1 {
                match self.batch_plan(&self.record_targets) {
                    Ok((payload, lanes)) => {
                        port = payload;
                        group = lanes;
                    }
                    Err(msg) => {
                        self.status = msg;
                        return;
                    }
                }
            } else if let Some(track) = self.record_targets.first()
                && let Err(msg) = self.check_take_target(track)
            {
                self.status = msg;
                return;
            }
            if loops {
                let Some(s) = &self.state else { return };
                if s.music.cycle.is_none() {
                    self.status =
                        crate::tr("Выделите фрагмент и нажмите ] для задания петли").into();
                    return;
                }
                if s.music.punch_in || s.music.punch_out {
                    self.status = crate::tr("Перед циклической записью отключите врезку").into();
                    return;
                }
                self.change(|p| p.timing.set("ranges", true));
            }
            if lead.is_some()
                && self.state.as_ref().is_none_or(|s| {
                    let t = &s.snap.session.transport;
                    s.music.punch_in
                        || s.music.punch_out
                        || !t.stopped
                        || t.analysis
                            .as_ref()
                            .is_some_and(|a| a.range_play || a.loop_play)
                })
            {
                self.status =
                    crate::tr("Остановите транспорт и отключите врезку и петлю перед предпуском")
                        .into();
                return;
            }
            if port == "@MIDI" || group.iter().any(|(_, width)| *width == 0) {
                self.keys.release_all(false);
                self.keys.send(&self.tx);
            }
            self.send(Action::Record(
                port,
                self.record_targets.first().cloned(),
                loops,
                lead,
                group,
            ))
        } else {
            self.status = crate::tr(
                "Для записи выберите вход дорожки или подключите порт в матрице (Alt+Shift+A)",
            )
            .into();
        }
    }
    fn jump(&mut self, next: bool) {
        if let Some(s) = &self.state {
            let here = s.snap.session.transport.sample;
            let pos = s
                .regions
                .iter()
                .map(|r| r.start)
                .filter(|&p| if next { p > here } else { p < here })
                .min_by_key(|p| p.abs_diff(here));
            if let Some(p) = pos {
                self.send(Action::Seek(p));
            }
        }
    }
    fn capture_stop_key(&self, k: &KeyDownEvent) -> bool {
        k.keystroke.key == "space"
            && k.keystroke.modifiers == Modifiers::default()
            && (self.arming || self.state.as_ref().is_some_and(|s| s.punch.is_some()))
    }
    fn key(&mut self, k: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.installer.open {
            if k.keystroke.key == "escape" {
                self.hide_installer();
            }
            return;
        }
        if self.fader_key(&k.keystroke) {
            return;
        }
        if self.shuttle.held() {
            if k.keystroke.key == "escape" {
                self.end_shuttle();
            }
            if k.keystroke.key == "space" {
                self.end_shuttle();
                self.shuttle_to(0.);
            }
            return;
        }
        if k.keystroke.key == "escape" && self.saving_take.cancel() {
            self.status = crate::tr("Переход отменён · сохраняю дубль").into();
            return;
        }
        if k.keystroke.key == "escape" && cx.stop_active_drag(w) {
            return;
        }
        if k.keystroke.key == "escape" && self.adjusting.is_some() {
            self.cancel_drag();
            return;
        }
        // A local escape hatch to stop capture survives a remapped play action.
        if self.capture_stop_key(k)
            && self.settings.is_none()
            && self.preferences.is_none()
            && self.floating.is_none()
            && self.menu.is_none()
        {
            if !k.is_held {
                self.send(Action::Stop);
            }
            return;
        }
        if self.queue_key(&k.keystroke)
            || self.manager_key(&k.keystroke)
            || self.session_key(&k.keystroke, cx)
            || self.import_key(&k.keystroke, cx)
            || self.cue_text_key(&k.keystroke, cx)
            || self.note_key(&k.keystroke, cx)
            || self.version_key(&k.keystroke, cx)
            || self.settings_key(k, cx)
            || self.preferences_key(&k.keystroke, cx)
            || self.menu_key(k, w, cx)
            || self.export_key(&k.keystroke, cx)
            || self.numeric_key(&k.keystroke, cx)
            || self.remove_key(&k.keystroke)
            || self.duplicate_key(&k.keystroke)
            || self.channels_key(&k.keystroke, cx)
            || self.inspector_key(&k.keystroke, cx)
            || self.browser_key(&k.keystroke, cx)
            || self.shortcut_override(k, w, cx)
            || self.room_shortcut(k, w, cx)
            || (k.keystroke.modifiers.alt
                && !k.keystroke.modifiers.control
                && !k.keystroke.modifiers.shift
                && matches!(k.keystroke.key.as_str(), "o" | "щ" | "j" | "о")
                && self.floating.is_none()
                && self.gesture.is_none()
                && {
                    if !k.is_held {
                        if matches!(k.keystroke.key.as_str(), "j" | "о") {
                            self.run_shortcut(5, 21, w, cx);
                        } else {
                            self.run_shortcut(0, 19, w, cx);
                        }
                    }
                    true
                })
            || self.timing_key(&k.keystroke, cx)
        {
            return;
        }
        if k.is_held {
            return;
        }
        let key = &k.keystroke;
        if key.key == "escape" && self.gesture.is_none() && self.cancel_prepared() {
            return;
        }
        if key.modifiers.control && !key.modifiers.alt {
            match key.key.as_str() {
                "n" | "т" if !key.modifiers.shift => {
                    self.startup(2, cx);
                    return;
                }
                "o" | "щ" => {
                    self.startup(if key.modifiers.shift { 0 } else { 1 }, cx);
                    return;
                }
                _ => (),
            }
        }
        if key.modifiers.control
            && key.modifiers.shift
            && !key.modifiers.alt
            && matches!(key.key.as_str(), "s" | "ы")
        {
            self.open_version(false);
            return;
        }
        if key.modifiers.control
            && key.modifiers.alt
            && !key.modifiers.shift
            && matches!(key.key.as_str(), "f" | "а")
        {
            w.toggle_fullscreen();
            return;
        }
        if key.modifiers.control
            && !key.modifiers.shift
            && !key.modifiers.alt
            && matches!(key.key.as_str(), "i" | "ш")
        {
            self.open_import(cx);
            return;
        }
        if self.menu.is_none()
            && self.gesture.is_none()
            && matches!(self.views.current.page, Page::Editor | Page::Split)
            && !key.modifiers.control
            && !key.modifiers.platform
            && !key.modifiers.alt
            && key.modifiers.shift
            && let Some(n) = (match key.key.as_str() {
                "s" | "ы" => Some(36),
                "v" | "м" => Some(37),
                _ => None,
            })
        {
            self.menu_action(4, n, w, cx);
            return;
        }
        if self.note_shortcut(key)
            || self.transport_key(key)
            || self.midi_shortcut(key)
            || self.clip_key(key)
            || self.shortcut(key, w, cx)
        {
            return;
        }
        if key.modifiers.shift
            && !key.modifiers.alt
            && !key.modifiers.control
            && matches!(key.key.as_str(), "left" | "right")
            && self.state.as_ref().is_some_and(|s| s.film.is_some())
        {
            self.send(Action::Frame(key.key == "right"));
            return;
        }
        if key.modifiers.alt
            && key.modifiers.shift
            && self.state.as_ref().is_some_and(|s| s.film.is_some())
        {
            let op = match key.key.as_str() {
                "s" | "ы" => "split",
                "i" | "ш" => "in",
                "o" | "щ" => "out",
                "left" => "left",
                "right" => "right",
                "delete" => "remove",
                "z" | "я" => "undo",
                "y" | "н" => "redo",
                _ => return,
            };
            self.send(Action::Film(op));
            return;
        }
        if key.modifiers.alt {
            match key.key.as_str() {
                "left" => self.send(Action::Step(-1)),
                "right" => self.send(Action::Step(1)),
                "r" | "к" => self.send(Action::Step(0)),
                _ => (),
            }
            return;
        }
        match (
            key.modifiers.control || key.modifiers.platform,
            key.key.as_str(),
        ) {
            (false, "backspace" | "delete") if self.roll.enabled => self.note_action(9),
            (false, "space") => self.toggle(),
            (false, "home") => self.session_edge(false),
            (false, "end") => self.session_edge(true),
            (false, "left") => self.jump(false),
            (false, "right") => self.jump(true),
            (false, "+" | "=") => self.zoom(1),
            (false, "-") => self.zoom(-1),
            (false, "0") => self.zoom(0),
            (true, "s" | "ы") => self.send(Action::Save),
            (true, "r" | "к") if !key.modifiers.shift => self.send(Action::Redo),
            (true, "z" | "я") => self.send(if key.modifiers.shift {
                Action::Redo
            } else {
                Action::Undo
            }),
            _ => (),
        }
    }
}

#[derive(Clone, Copy)]
struct Scale {
    dpi: f32,
    start: i64,
    span: i64,
    width: f32,
    left: f32,
}
impl Scale {
    fn x(self, p: i64) -> f32 {
        ((p - self.start) as f64 * self.width as f64 / self.span as f64) as f32
    }
    fn time(self, x: Pixels) -> i64 {
        // XI2 delivers slightly fractional coordinates even on whole physical pixels.
        let x = (f32::from(x) * self.dpi).round() / self.dpi;
        self.start
            + ((f64::from(x - self.left) / f64::from(self.width)).clamp(0., 1.) * self.span as f64)
                .round() as i64
    }
}
fn line(x: f32, c: u32) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top_0()
        .bottom_0()
        .w(px(1.))
        .bg(rgb(c))
}
impl Live {
    fn cue_bar(&self, cx: &Context<Self>, s: &State, cues: &super::cues::Sheet) -> Div {
        let lead = cues.lead;
        let scope = s
            .model
            .tracks
            .iter()
            .find(|t| t.id == cues.scope)
            .map(|t| t.name.as_str())
            .unwrap_or(crate::tr("Весь проект"));
        let text = if cues.ids.is_empty() {
            crate::tr("Нет реплик по фильтру").into()
        } else {
            let here = s.snap.session.transport.sample;
            let position = cues
                .window(here, here + 1)
                .find(|&i| cues.bounds(i).1 > here)
                .or(cues.selected)
                .or_else(|| cues.choose(here, 1))
                .unwrap_or(cues.ids.len() - 1);
            let r = cues.row(position);
            format!(
                "{}/{}     {}   {}",
                position + 1,
                cues.ids.len(),
                r.actor,
                r.text.replace('\n', " ")
            )
        };
        let shown = cues.visible;
        let auto = s.snap.session.transport.auto_play;
        row()
            .h(px(36.))
            .px_2()
            .bg(rgb(0x2c3032))
            .child(
                btn(cx, "project", scope.to_string(), false, |v, _, _| {
                    v.send(Action::Scope(String::new()))
                })
                .max_w(px(155.))
                .truncate(),
            )
            .child(btn(
                cx,
                "show",
                if shown {
                    crate::tr("Скрыть")
                } else {
                    crate::tr("Показать")
                },
                false,
                move |v, _, _| v.send(Action::Visible(!shown)),
            ))
            .child(btn(cx, "prior", "◀", false, |v, _, _| {
                v.send(Action::Step(-1))
            }))
            .child(btn(
                cx,
                "repeat",
                crate::tr("Повтор"),
                false,
                |v, _, _| v.send(Action::Step(0)),
            ))
            .child(btn(cx, "next-cue", "▶", false, |v, _, _| {
                v.send(Action::Step(1))
            }))
            .child(label(text, 0xf2d597).truncate().flex_1().min_w_0())
            .child(btn(
                cx,
                "cue-autoplay",
                crate::tr("Автовоспр."),
                auto,
                move |v, _, _| v.send(Action::AutoPlay(!auto)),
            ))
            .child(btn(cx, "lead-dec", "−", false, move |v, _, _| {
                v.send(Action::Lead(lead.saturating_sub(100)))
            }))
            .child(label(
                crate::i18n::message("Отступ {lead} мс", &[format_args!("{lead}")]),
                INK,
            ))
            .child(btn(cx, "lead-inc", "+", false, move |v, _, _| {
                v.send(Action::Lead(lead + 100))
            }))
    }
}
fn shade(a: u32, b: u32) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(a), 0.),
        linear_color_stop(rgb(b), 1.),
    )
}
fn tool(
    cx: &Context<Live>,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    on: bool,
    f: impl Fn(&mut Live, &mut Window, &mut Context<Live>) + 'static,
) -> Stateful<Div> {
    btn(cx, id, text, on, f)
        .h(px(21.))
        .px_1()
        .text_size(px(12.))
        .rounded(px(4.))
}
fn stack() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn pack() -> Div {
    row().gap(px(2.))
}
fn field(text: impl Into<SharedString>) -> Div {
    label(text, INK)
        .flex()
        .h(px(20.))
        .flex_none()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(BLACK))
        .bg(shade(0x515050, 0x353434))
        .when_some(dialog_style::current(), |b, c| {
            b.bg(rgb(c.base)).border_color(rgb(c.edge))
        })
        .overflow_hidden()
}
