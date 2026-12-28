// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-04. One isolated helper per open admitted insert.
//! No shared audio buffers. Only the owner can issue validated console edits.
use super::*;
#[cfg(target_os = "linux")]
use std::{
    os::fd::OwnedFd,
    os::unix::net::UnixDatagram,
    process::{Child, Command, Stdio},
};

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq)]
enum Ride {
    Port(u32),
    All,
}

pub(super) struct Editor {
    route: String,
    slot: String,
    uri: String,
    ready: bool,
    readings: u64,
    graphs: u64,
    dropped: u64,
    meters: Vec<(u32, f32)>,
    #[cfg(target_os = "linux")]
    cascade: u8,
    #[cfg(target_os = "linux")]
    pressed: bool,
    #[cfg(target_os = "linux")]
    preview: Option<u64>,
    #[cfg(target_os = "linux")]
    riding: std::collections::BTreeMap<u32, f64>,
    #[cfg(target_os = "linux")]
    pass_port: Option<Ride>,
    #[cfg(target_os = "linux")]
    changed: bool,
    #[cfg(target_os = "linux")]
    stop: bool,
    #[cfg(target_os = "linux")]
    helper: Option<Child>,
    #[cfg(target_os = "linux")]
    pipe: UnixDatagram,
    #[cfg(target_os = "linux")]
    opened: Instant,
    #[cfg(target_os = "linux")]
    synced: Option<u64>,
    #[cfg(target_os = "linux")]
    changes: std::collections::BTreeMap<u32, (f64, Instant)>,
}
const RNNOISE: &str = "ABCDEF019182FAEB5765726D526E6E31";
pub(super) fn available() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("DAWLAB_DISABLE_EXTERNAL_UI").as_deref()
            != Some(std::ffi::OsStr::new("1"))
}
pub(super) fn has_module(uri: &str) -> bool {
    uri == RNNOISE
        || (uri.len() == 32
            && uri.starts_with("64737020")
            && uri.bytes().all(|c| c.is_ascii_hexdigit()))
        || uri.starts_with("http://lsp-plug.in/plugins/lv2/")
        || uri.starts_with("http://calf.sourceforge.net/plugins/")
        || uri.starts_with("http://eq10q.sourceforge.net/eq/eq")
}
pub(super) fn supported(slot: &Slot) -> bool {
    available() && (slot.windows || has_module(&slot.uri))
}
#[cfg(target_os = "linux")]
impl Drop for Editor {
    fn drop(&mut self) {
        let Some(mut helper) = self.helper.take() else {
            return;
        };
        if matches!(helper.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.pipe.send(b"quit");
        std::thread::spawn(move || {
            for _ in 0..50 {
                if matches!(helper.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = helper.kill();
            let _ = helper.wait();
        });
    }
}
impl Editor {
    pub(super) fn pending(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            !self.changes.is_empty() || !self.riding.is_empty()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
    pub(super) fn target(&self) -> (&str, &str) {
        (&self.route, &self.slot)
    }
    pub(super) fn graphs_active(&self) -> bool {
        self.ready
            && (self.uri.starts_with("http://lsp-plug.in/plugins/lv2/")
                || (self.uri.len() == 32 && self.uri.starts_with("64737020")))
    }
    pub(super) fn status(&self) -> Value {
        json!({"route":self.route,"slot":self.slot,"ready":self.ready,"uri":self.uri,"graph_packets":self.graphs,"skipped_packets":self.dropped,"meter_packets":self.readings,"ports":self.meters})
    }
    #[cfg(target_os = "linux")]
    fn start(
        route: &str,
        slot: &Slot,
        title: &str,
        cascade: u8,
        scale: f32,
        rate: u32,
        screen: Option<&host::Screen>,
    ) -> std::io::Result<Self> {
        let (pipe, helper) =
            start_helper(&slot.uri, slot.vst3, title, cascade, scale, rate, screen)?;
        Ok(Self {
            route: route.into(),
            slot: slot.id.clone(),
            uri: slot.uri.clone(),
            pipe,
            helper: Some(helper),
            ready: false,
            readings: 0,
            graphs: 0,
            dropped: 0,
            meters: Vec::new(),
            cascade,
            pressed: false,
            preview: None,
            riding: Default::default(),
            pass_port: None,
            changed: false,
            stop: false,
            opened: Instant::now(),
            synced: None,
            changes: Default::default(),
        })
    }
    #[cfg(target_os = "linux")]
    pub(super) fn meters(&mut self, data: &daw_control::engine::EditorLevels) {
        use std::fmt::Write;
        if !self.ready
            || self.stop
            || self.slot != data.slot
            || self.uri != data.uri
            || self.route != data.route
        {
            return;
        }
        let mut msg = String::new();
        for &(index, value) in &data.values {
            if self.riding.contains_key(&index) {
                continue;
            }
            if value.is_finite() {
                let _ = writeln!(msg, "{index} {value:e}");
            }
        }
        if !msg.is_empty() && self.pipe.send(msg.as_bytes()).is_ok() {
            self.readings += 1;
            self.meters.clone_from(&data.values);
        }
        use base64::prelude::{BASE64_STANDARD, Engine as _};
        if self.graphs_active() {
            for graphic in &data.graphs {
                if graphic.len() > 240300
                    || !BASE64_STANDARD
                        .decode(graphic)
                        .is_ok_and(|bytes| self.pipe.send(&bytes).is_ok())
                {
                    self.dropped += 1;
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn cancel(&mut self) {
        if self.preview.take().is_some() {
            self.changes.clear();
            self.synced = None;
        }
    }
    #[cfg(target_os = "linux")]
    fn pass_message(&self, held: bool) -> Option<Value> {
        if self.riding.is_empty() {
            return None;
        }
        let mut a = json!({"op":"automation.touch","track":self.route,"slot":self.slot,
                    "held":held,"native":true});
        match self.pass_port? {
            Ride::Port(index) => {
                a["index"] = json!(index);
                a["value"] = json!(self.riding.get(&index)?);
            }
            Ride::All => {
                a["indices"] = json!(self.riding.keys().collect::<Vec<_>>());
                a["values"] = json!(self.riding.values().collect::<Vec<_>>());
            }
        }
        Some(a)
    }
    #[cfg(target_os = "linux")]
    fn exchange(
        &mut self,
        s: &State,
        busy: bool,
        region: Option<&Slot>,
    ) -> Result<Option<(Value, bool)>, bool> {
        let slot = region
            .filter(|p| p.uri == self.uri)
            .or_else(|| {
                s.music
                    .console
                    .iter()
                    .find(|r| r.id == self.route)
                    .and_then(|r| {
                        r.slots
                            .iter()
                            .find(|fx| fx.id == self.slot && !fx.frozen && fx.uri == self.uri)
                    })
            })
            .ok_or(false)?;
        let status = self
            .helper
            .as_mut()
            .ok_or(true)?
            .try_wait()
            .map_err(|_| true)?;
        if status.is_some_and(|s| !s.success()) {
            return Err(true);
        }
        if self
            .preview
            .is_some_and(|revision| revision != s.snap.version.revision)
        {
            // Another edit won the race. Never apply the old value to its successor.
            self.changes.clear();
            return Err(false);
        }
        let pass = s.snap.session.transport.fader_pass();
        let live = pass.filter(|p| p.track == self.route && p.slot.as_ref() == Some(&self.slot));
        let live_port = live.map(|p| p.index.map_or(Ride::All, Ride::Port));
        let armed = |id| live.is_some_and(|p| p.index == Some(id) || p.indices.contains(&id));
        if self.pass_port != live_port {
            self.synced = None;
            self.changes.clear();
            self.riding.clear();
            self.changed = false;
            self.pass_port = live_port;
        }
        let mut buf = [0; 96];
        for _ in 0..128 {
            let count = match self.pipe.recv(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return Err(true),
            };
            let Ok(line) = std::str::from_utf8(&buf[..count]) else {
                continue;
            };
            if line == "down" || line == "lift" {
                self.pressed = line == "down";
                continue;
            }
            if let Some(n) = line
                .strip_prefix("graphs ")
                .and_then(|s| s.parse::<u32>().ok())
            {
                self.graphs += u64::from(n.min(48));
                continue;
            }
            if line == "ready" {
                self.ready = true;
                continue;
            }
            let Some((id, val)) = line.split_once(' ') else {
                continue;
            };
            let (Ok(id), Ok(value)) = (id.parse::<u32>(), val.parse::<f64>()) else {
                continue;
            };
            if !value.is_finite() {
                continue;
            }
            let Some(p) = slot.controls.iter().find(|p| p.index == id) else {
                continue;
            };
            if (pass.is_some() || !p.writable) && !armed(id)
                || s.punch.is_some()
                || value < p.min - 0.00001
                || value > p.max + 0.00001
            {
                self.synced = None;
                continue;
            }
            let value = value.clamp(p.min, p.max);
            // Some LV2 editors echo unchanged Q, type and enable values
            // while moving a filter. Do not seed an untouched empty lane.
            if live_port.is_some()
                && value as f32 == p.value as f32
                && !self.riding.contains_key(&id)
                && !self.changes.contains_key(&id)
                && p.automation.as_ref().is_some_and(|l| l.points.is_empty())
                && !live.is_some_and(|a| a.ports.iter().any(|q| q.index == Some(id)))
            {
                continue;
            }
            if live_port.is_none()
                && value as f32 == p.value as f32
                && self.preview.is_none()
                && !busy
            {
                self.changes.remove(&id);
            } else {
                self.changes.insert(id, (value, Instant::now()));
                self.changed = true;
            }
        }
        // Drain the datagrams sent just before a normal WM_DELETE_WINDOW.
        self.stop |= status.is_some();
        if self.stop && self.changes.is_empty() && self.riding.is_empty() {
            return Err(!self.ready);
        }
        if !self.ready {
            return if self.opened.elapsed() > Duration::from_secs(8) {
                Err(true)
            } else {
                Ok(None)
            };
        }
        if busy {
            return Ok(None);
        }
        if !self.stop && self.synced != Some(s.snap.version.revision) {
            use std::fmt::Write;
            let mut msg = String::new();
            for p in &slot.controls {
                if !self.changes.contains_key(&p.index) && !armed(p.index) {
                    let _ = writeln!(msg, "{} {:e}", p.index, p.value as f32);
                }
            }
            // Empty packets are EOF to the LV2 helper. An insert-wide pass
            // can borrow every single control in this window.
            if !msg.is_empty()
                && let Err(e) = self.pipe.send(msg.as_bytes())
            {
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    return Ok(None);
                }
                return Err(true);
            }
            self.synced = Some(s.snap.version.revision);
        }
        if s.punch.is_some() {
            self.changes.clear();
            return Ok(None);
        }
        if live_port.is_some() {
            let held = self.pressed && !self.stop;
            let fresh = !self.changes.is_empty();
            for (id, (value, _)) in std::mem::take(&mut self.changes) {
                self.riding.insert(id, value);
            }
            // Coalescing on the owner thread is safe only with complete XY
            // gestures. A later update of one axis must include the other.
            if (fresh || !held)
                && let Some(message) = self.pass_message(held)
            {
                if !held {
                    self.riding.clear()
                }
                return Ok(Some((message, !held)));
            }
            return Ok(None);
        }
        // Send a cumulative set, even if a port returned to its original
        // value. This lets undo restore all controls of a multi-axis widget.
        if !self.changes.is_empty() {
            let finish = self.stop
                || (!self.pressed
                    && (self.preview.is_some()
                        || self
                            .changes
                            .values()
                            .all(|(_, at)| at.elapsed() >= Duration::from_millis(95))));
            if !finish && (region.is_some() || !self.changed || !self.pressed) {
                return Ok(None);
            }
            let indices = self.changes.keys().copied().collect::<Vec<_>>();
            let values = self
                .changes
                .values()
                .map(|(value, _)| *value)
                .collect::<Vec<_>>();
            self.changed = false;
            if finish {
                self.changes.clear();
                self.synced = None;
                self.preview = None;
            } else {
                self.preview = Some(s.snap.version.revision);
            }
            if let Some(region) = self.route.strip_prefix("region:") {
                return Ok(Some((
                    json!({"op":"clip.fx_values","region":region,"slot":self.slot,"indices":indices,"values":values}),
                    true,
                )));
            }
            return Ok(Some((
                json!({"op":"console.values","route":self.route,"slot":self.slot,"indices":indices,"values":values}),
                finish,
            )));
        }
        Ok(None)
    }
}
impl Live {
    pub(super) fn editor_visible(&self, route: &str, id: &str) -> bool {
        self.inline_slot(route, id).is_some_and(|p| p.editor_open)
            || self.native_ui.iter().any(|e| e.target() == (route, id))
    }
    pub(super) fn native_editor(
        &mut self,
        route: &str,
        id: &str,
        enable: bool,
    ) -> Result<(), String> {
        if enable
            && let Some(slot) = self.inline_slot(route, id)
            && (self.host.is(route, id)
                || self.host.private()
                || (!slot.windows
                    && (std::env::var_os("DISPLAY").is_none()
                        || ((slot.uri.contains("calf.sourceforge")
                            || slot.uri.contains("eq10q.sourceforge"))
                            && self.host.settings.scale(self.editor_scale) > 1.))))
        {
            return self.rack_open(route, id, true);
        }
        if !enable && self.host.request_close(route, id) {
            return Ok(());
        }
        self.dispatch_editor(route, id, enable)
    }
    pub(super) fn dispatch_editor(
        &mut self,
        route: &str,
        id: &str,
        enable: bool,
    ) -> Result<(), String> {
        if self.inline_slot(route, id).is_some_and(|p| p.windows) {
            if !available() || self.waiting {
                return Err(crate::tr("Окно сейчас недоступно").into());
            }
            self.floating = None;
            self.dismiss_menu();
            self.send(Action::Console(
                json!({"op":"console.windows_editor","route":route,"slot":id,"enabled":enable,"scale":self.editor_scale.clamp(1.,4.)}),
            ));
            return Ok(());
        }
        if let Some(i) = self
            .native_ui
            .iter()
            .position(|e| e.target() == (route, id))
        {
            if !enable {
                #[cfg(target_os = "linux")]
                if self.native_ui[i].pending() {
                    // A close request while a knob is down should commit all
                    // changed ports once, before letting the helper exit.
                    self.native_ui[i].stop = true;
                    return Ok(());
                }
                self.native_ui.remove(i);
                return Ok(());
            }
            #[cfg(target_os = "linux")]
            {
                let editor = &self.native_ui[i];
                if editor.stop {
                    return Err(crate::tr("Окно ещё закрывается").into());
                }
                editor
                    .pipe
                    .send(b"raise")
                    .map_err(|_| crate::tr("Окно эффекта не отвечает"))?;
                let editor = self.native_ui.remove(i);
                self.native_ui.push(editor);
                if !route.starts_with("region:") {
                    self.floating = None;
                }
                self.dismiss_menu();
                return Ok(());
            }
        }
        if !enable {
            return Err(crate::tr("Окно этой вставки не открыто").into());
        }
        if self.inline_slot(route, id).is_some_and(|p| p.frozen) {
            return Err(crate::tr("Сначала разморозьте дорожку").into());
        }
        self.editor_capacity(route, id)?;
        let region = route.strip_prefix("region:");
        let strip = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == route));
        let slot = region
            .and_then(|rid| Self::region_slot(self.floating.as_ref(), rid, id))
            .or_else(|| strip.and_then(|r| r.slots.iter().find(|p| p.id == id)))
            .filter(|p| supported(p))
            .ok_or(crate::tr("Нет поддерживаемого модуля интерфейса"))?;
        #[cfg(target_os = "linux")]
        {
            let cascade = (0..8u8)
                .find(|n| !self.native_ui.iter().any(|e| e.cascade == *n))
                .ok_or(crate::tr(
                    "Открыто восемь окон плагинов. Закройте одно из них",
                ))?;
            let label = strip
                .map(|r| r.name.as_str())
                .or_else(|| Some(self.state.as_ref()?.shapes.get(region?)?.name.as_str()))
                .unwrap_or(route);
            let name = label
                .chars()
                .filter(|c| !c.is_control())
                .take(70)
                .collect::<String>();
            let title = format!("{name}  ·  #{id}");
            let uri = slot.uri.clone();
            let rate = self.state.as_ref().map_or(0, |s| s.model.rate);
            let editor = Editor::start(
                route,
                slot,
                &title,
                cascade,
                if self.host.is(route, id) {
                    1.
                } else {
                    self.editor_scale
                },
                rate,
                self.host.native(route, id),
            )
            .map_err(|e| e.to_string())?;
            self.native_ui.push(editor);
            self.close_panel(route, id);
            if region.is_none() {
                self.floating = None;
            }
            self.dismiss_menu();
            self.status = crate::i18n::message("Открываю окно {uri}…", &[format_args!("{uri}")]);
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = slot;
            Err(crate::tr("Окно плагина требует Linux и X11").into())
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn poll_native(&mut self, cx: &mut Context<Self>) {
        if self.native_ui.is_empty() {
            return;
        }
        if self.state.is_none() {
            self.native_ui.clear();
            return;
        }
        // Newest first. Exactly one gesture can audition in libardour.
        // Drain every socket even while the preceding edit awaits a revision.
        for i in (0..self.native_ui.len()).rev() {
            let editor = &self.native_ui[i];
            let current = if let Some(rid) = editor.route.strip_prefix("region:") {
                let Some(slot) = Self::region_slot(self.floating.as_ref(), rid, &editor.slot)
                else {
                    self.native_ui.remove(i);
                    cx.notify();
                    continue;
                };
                Some(slot)
            } else {
                None
            };
            let region = current.is_some();
            let pending = region && self.region_fx_pending();
            let s = self.state.as_ref().unwrap();
            let editor = &mut self.native_ui[i];
            let ready = editor.ready;
            let active = editor.preview.is_some();
            let busy = self.waiting
                || (self.adjusting.is_some() && !active)
                || self.closing
                || self.offline
                || s.snap.session.transport.exporting()
                || pending
                || (region && s.snap.session.transport.rolling);
            match editor.exchange(s, busy, current) {
                Ok(Some((edit, _))) if edit["op"] == "automation.touch" => {
                    self.queue_level(s.snap.version.revision, edit);
                }
                Ok(Some((edit, _))) if region => self.issue_region_fx(Action::Clip(edit), 0),
                Ok(Some((edit, finish))) => self.audition(Action::Console(edit), finish),
                Ok(None) if editor.ready && !ready => {
                    self.status = crate::tr("Окно плагина открыто").into();
                    cx.notify()
                }
                Ok(None) => (),
                Err(failed) => {
                    let editor = self.native_ui.remove(i);
                    if let Some(message) = editor.pass_message(false)
                        && editor
                            .riding
                            .keys()
                            .any(|&i| self.writing_port(&editor.route, &editor.slot, i).is_some())
                    {
                        self.queue_level(s.snap.version.revision, message);
                    }
                    if active {
                        self.cancel_level()
                    }
                    if failed && region {
                        self.status =
                            crate::tr("Модуль LV2 недоступен. Используйте регуляторы области")
                                .into();
                    } else if failed && self.open_panel(&editor.route, &editor.slot, "").is_ok() {
                        self.status =
                            crate::tr("Свой интерфейс недоступен. Открыта панель параметров")
                                .into();
                    } else {
                        self.status = crate::tr("Окно эффекта закрыто").into();
                    }
                    cx.notify()
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn start_helper(
    uri: &str,
    vst: bool,
    title: &str,
    cascade: u8,
    scale: f32,
    rate: u32,
    screen: Option<&host::Screen>,
) -> std::io::Result<(UnixDatagram, Child)> {
    let helper = std::env::current_exe()?
        .parent()
        .and_then(|p| p.parent())
        .ok_or_else(|| std::io::Error::other(crate::tr("Нет каталога GPUI")))?
        .join("host/dawlab-lv2-editor");
    let gtk = helper.with_file_name("dawlab-gtk2-editor");
    let helper = if vst {
        helper.with_file_name("dawlab-engine")
    } else if !uri.starts_with("http://lsp-plug.in/") && gtk.is_file() {
        gtk
    } else {
        helper
    };
    let (pipe, peer) = UnixDatagram::pair()?;
    pipe.set_nonblocking(true)?;
    let mut command = Command::new(helper);
    if let Some(d) = screen {
        d.assign(&mut command);
    }
    let helper = command
        .arg(uri)
        .args(vst.then_some("--vst3-editor"))
        .env("DAWLAB_EDITOR_SCALE", scale.clamp(1., 3.).to_string())
        .env("DAWLAB_INSERT_LABEL", title)
        .env("DAWLAB_EDITOR_RATE", rate.to_string())
        .env("DAWLAB_EDITOR_CASCADE", cascade.to_string())
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .stdout(Stdio::null())
        .spawn()?;
    Ok((pipe, helper))
}
