// SPDX-License-Identifier: GPL-3.0-or-later
//! Logical pixels, display-only preferences and viewport animation. No engine handles.
mod presets;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    time::Instant,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Page {
    #[default]
    Editor,
    Mixer,
    Split,
    Recorder,
    Cues,
    Piano,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Follow {
    Off,
    #[default]
    Page,
    Smooth,
    Fixed,
}
impl Follow {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Page,
            Self::Page => Self::Smooth,
            Self::Smooth => Self::Fixed,
            Self::Fixed => Self::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => crate::tr("Свободно"),
            Self::Page => crate::tr("Страницы"),
            Self::Smooth => crate::tr("Плавно"),
            Self::Fixed => crate::tr("По центру"),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Ripple {
    #[default]
    Off,
    Selected,
    Audio,
    Interview,
}
impl Ripple {
    pub fn caption(self) -> &'static str {
        match self {
            Self::Off | Self::Selected => crate::tr("Выбрано"),
            Self::Audio => crate::tr("Все аудио"),
            Self::Interview => crate::tr("Интервью"),
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "slide",
            Self::Selected => "ripple",
            Self::Audio => "ripple_audio",
            Self::Interview => "interview",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum RecordLead {
    Half,
    #[default]
    One,
    Two,
    Five,
    Bar,
    Bars,
}
impl RecordLead {
    pub(super) const CHOICES: [Self; 6] = [
        Self::Half,
        Self::One,
        Self::Two,
        Self::Five,
        Self::Bar,
        Self::Bars,
    ];
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Half => "half",
            Self::One => "one",
            Self::Two => "two",
            Self::Five => "five",
            Self::Bar => "bar",
            Self::Bars => "bars",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    #[serde(default)]
    pub tabs: cinema::Tabs,
    #[serde(default)]
    pub theme: cinema::Theme,
    #[serde(default)]
    pub metering: meter_options::Settings,
    #[serde(default)]
    pub timing: super::rulers::Timing,
    #[serde(default)]
    pub lock_time: bool,
    #[serde(default)]
    pub ripple: Ripple,
    #[serde(default)]
    pub lab_keys: bool,
    #[serde(default)]
    pub follow_knob: bool,
    #[serde(default)]
    pub pin_edited: bool,
    #[serde(default = "initial_favorites")]
    pub favorites: PluginMask,
    #[serde(default)]
    pub hidden_plugins: PluginMask,
    #[serde(default)]
    pub editors: editor_policy::Policy,
    #[serde(default)]
    pub bindings: bindings::Bindings,
    #[serde(default)]
    pub edit_at_head: bool,
    #[serde(default)]
    pub zoom_focus: navigation::Focus,
    #[serde(default = "overview::default_span")]
    pub mini_seconds: u32,
    pub page: Page,
    pub strip: bool,
    pub routes: bool,
    pub devices: bool,
    #[serde(default)]
    pub cue_tools: bool,
    #[serde(default)]
    pub hide_tips: bool,
    #[serde(default)]
    pub limit_shuttle: bool,
    #[serde(default)]
    pub record_lead: RecordLead,
    #[serde(default = "dialogue::initial_tail")]
    pub cue_tail: u32,
    #[serde(default)]
    pub clip_tools: bool,
    #[serde(default)]
    pub vertical_summary: bool,
    #[serde(default)]
    pub hide_summary: bool,
    #[serde(default = "overview::default_height")]
    pub summary_height: u16,
    pub regions: bool,
    #[serde(default)]
    pub browser: browser::Config,
    pub video: bool,
    pub ruler: bool,
    pub reduced: bool,
    pub follow: Follow,
    pub width: u16,
    pub list: u16,
    pub side: u16,
    #[serde(default)]
    pub browser_width: Option<u16>,
    pub dock: u16,
    pub height: u16,
    #[serde(default = "default_wave")]
    pub wave: u16,
    #[serde(default)]
    pub log_wave: bool,
    #[serde(default)]
    pub rms: bool,
    #[serde(default)]
    pub rectified: bool,
    #[serde(default)]
    pub hide_zero: bool,
    #[serde(default)]
    pub raw_wave: bool,
    #[serde(default)]
    pub hide_fx_waves: bool,
    pub tray: u16,
    #[serde(default = "default_fit_chain")]
    pub fit_chain: bool,
    pub mixer_top: bool,
    pub zoom: u32,
    #[serde(default)]
    pub zoom_quarters: u8,
}
// Keep both earlier mask encodings for existing profiles. Earlier
// profiles encoded each mask as one JSON integer. Preserve that wire
// form whenever none of the additional words are in use.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(from = "PluginWords", into = "PluginWords")]
pub(super) struct PluginMask([u64; 16]);
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PluginWords {
    Legacy(u64),
    Bank([u64; 4]),
    Extended([u64; 16]),
}
impl From<PluginWords> for PluginMask {
    fn from(v: PluginWords) -> Self {
        match v {
            PluginWords::Legacy(w) => {
                let mut m = Self::default();
                m.0[0] = w;
                m
            }
            PluginWords::Bank(words) => {
                let mut m = Self::default();
                m.0[..4].copy_from_slice(&words);
                m
            }
            PluginWords::Extended(words) => Self(words),
        }
    }
}
impl From<PluginMask> for PluginWords {
    fn from(v: PluginMask) -> Self {
        if v.0[1..].iter().all(|w| *w == 0) {
            Self::Legacy(v.0[0])
        } else if v.0[4..].iter().all(|w| *w == 0) {
            Self::Bank(v.0[..4].try_into().unwrap())
        } else {
            Self::Extended(v.0)
        }
    }
}
impl PluginMask {
    pub fn contains(&self, k: u16) -> bool {
        self.0
            .get(usize::from(k / 64))
            .is_some_and(|w| w & (1u64 << (k % 64)) != 0)
    }
    pub fn set(&mut self, k: u16, on: bool) {
        let Some(word) = self.0.get_mut(usize::from(k / 64)) else {
            return;
        };
        let bit = 1u64 << (k % 64);
        if on {
            *word |= bit;
        } else {
            *word &= !bit;
        }
    }
    pub fn disjoint(&self, other: &Self) -> bool {
        self.0.iter().zip(other.0).all(|(a, b)| a & b == 0)
    }
}
fn initial_favorites() -> PluginMask {
    PluginWords::Legacy(0x7f).into()
}
fn default_wave() -> u16 {
    1
}
fn default_fit_chain() -> bool {
    true
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            tabs: Default::default(),
            theme: Default::default(),
            timing: Default::default(),
            metering: Default::default(),
            lock_time: false,
            ripple: Ripple::Off,
            lab_keys: false,
            follow_knob: false,
            pin_edited: false,
            favorites: initial_favorites(),
            hidden_plugins: PluginMask::default(),
            editors: Default::default(),
            bindings: Default::default(),
            edit_at_head: false,
            zoom_focus: Default::default(),
            mini_seconds: overview::default_span(),
            page: Page::Editor,
            strip: true,
            routes: true,
            devices: false,
            cue_tools: false,
            hide_tips: false,
            limit_shuttle: false,
            record_lead: RecordLead::default(),
            cue_tail: dialogue::initial_tail(),
            clip_tools: false,
            vertical_summary: false,
            hide_summary: false,
            summary_height: overview::default_height(),
            regions: false,
            browser: Default::default(),
            video: false,
            ruler: true,
            reduced: false,
            follow: Follow::Page,
            width: 110,
            list: 288,
            side: 342,
            browser_width: Some(272),
            dock: 312,
            height: 100,
            wave: default_wave(),
            log_wave: true,
            rms: false,
            rectified: false,
            hide_zero: false,
            raw_wave: false,
            hide_fx_waves: false,
            tray: 248,
            fit_chain: default_fit_chain(),
            mixer_top: false,
            zoom: 1,
            zoom_quarters: 0,
        }
    }
}
impl Layout {
    pub fn favorite(&self, key: u16) -> bool {
        self.favorites.contains(key)
    }
    pub fn hidden(&self, key: u16) -> bool {
        self.hidden_plugins.contains(key)
    }
    pub fn set_plugin_flag(&mut self, key: u16, hidden: bool, enabled: bool) {
        let (target, other) = if hidden {
            (&mut self.hidden_plugins, &mut self.favorites)
        } else {
            (&mut self.favorites, &mut self.hidden_plugins)
        };
        target.set(key, enabled);
        if enabled {
            other.set(key, false);
        }
    }
    fn valid_geometry(&self) -> bool {
        (56..=336).contains(&self.height)
            && self.timing.valid()
            && self.zoom.is_power_of_two()
            && self.zoom <= 1 << 30
            && self.zoom_quarters < 4
            && (self.zoom < 1 << 30 || self.zoom_quarters == 0)
    }
    pub fn decode(data: &[u8]) -> Option<Self> {
        let v: Self = serde_json::from_slice(data).ok()?;
        (v.editors.valid()
            && v.favorites.disjoint(&v.hidden_plugins)
            && v.metering.valid()
            && v.cue_tail <= 30000
            && (100..=196).contains(&v.width)
            && (164..=420).contains(&v.list)
            && (216..=720).contains(&v.side)
            && v.browser_width.is_none_or(|w| (216..=720).contains(&w))
            && (172..=820).contains(&v.dock)
            && v.valid_geometry()
            && (110..=420).contains(&v.tray)
            && (21..=240).contains(&v.summary_height)
            && overview::SPANS.contains(&v.mini_seconds)
            && matches!(v.wave, 1 | 2 | 4 | 8))
        .then_some(v)
    }
    pub fn fitted(self, w: f32, h: f32) -> Self {
        let mut p = self;
        // Reserve the transport, toolbar, optional cue controls and footer.
        let mut space = (h - 196.).max(0.) as u16;
        p.list = p.list.min((w as u16).saturating_sub(665).max(164));
        if p.regions && !p.video {
            p.side = p.browser_width.unwrap_or(p.side);
        }
        p.side = p.side.min((w as u16).saturating_sub(700).max(216));
        let minimum = if p.page == Page::Split { 390 } else { 194 };
        if !p.hide_summary && matches!(p.page, Page::Editor | Page::Split) {
            let reserve = minimum
                + if p.devices && space >= minimum + 115 {
                    115
                } else {
                    0
                };
            p.summary_height = p.summary_height.min(21 + space.saturating_sub(reserve));
            space = space.saturating_sub(p.summary_height - 21);
        }
        p.devices &= space >= minimum + 115;
        p.tray = p.tray.min(space.saturating_sub(minimum + 5).max(110));
        let free = space.saturating_sub(if p.devices { p.tray + 5 } else { 0 });
        p.dock = p.dock.min(free.saturating_sub(218).max(146));
        if p.page == Page::Split && free.saturating_sub(p.dock + 5) < 194 {
            p.ruler = false;
        }
        if w < 1130. && p.video {
            p.regions = false;
        }
        if w < 975. && (p.video || p.regions) {
            p.strip = false;
        }
        p
    }
    fn path() -> Option<std::path::PathBuf> {
        crate::ui::layout::config_path().map(|p| p.with_file_name("live-v1.json"))
    }
    pub fn load() -> io::Result<Option<Self>> {
        let Some(path) = Self::path() else {
            return Ok(None);
        };
        Self::read_path(&path)
    }
    fn read_path(path: &std::path::Path) -> io::Result<Option<Self>> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // Bindings, LV2 policies and meter defaults share this bounded profile.
        if !meta.is_file() || meta.len() > 64 * 1024 {
            return Err(io::Error::other(crate::tr("Некорректный файл вида")));
        }
        Self::decode(&std::fs::read(path)?)
            .map(Some)
            .ok_or_else(|| io::Error::other(crate::tr("Неизвестный формат вида")))
    }
    pub fn save(self) -> io::Result<()> {
        let path =
            Self::path().ok_or_else(|| io::Error::other(crate::tr("Нет каталога настроек")))?;
        let parent = path.parent().unwrap();
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        let data = serde_json::to_vec_pretty(&self)?;
        if data.len() > 64 * 1024 {
            return Err(io::Error::other(crate::tr("Настройки превышают 64 КиБ")));
        }
        file.write_all(&data)?;
        file.persist(path)?;
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lane {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub inserts: std::collections::BTreeMap<String, inline::Controls>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation: Vec<fx_lane::Endpoint>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fx_heights: std::collections::BTreeMap<String, u16>,
    #[serde(default)]
    pub stacked: bool,
    pub height: u16,
    pub narrow: bool,
    pub visible: bool,
}
impl Lane {
    pub fn set_fx_height(&mut self, key: String, h: u16) {
        if h == fx_lane::H as u16 {
            self.fx_heights.remove(&key);
        } else {
            self.fx_heights.insert(key, h);
        }
    }
}
impl Default for Lane {
    fn default() -> Self {
        Self {
            inserts: Default::default(),
            automation: Vec::new(),
            fx_heights: Default::default(),
            stacked: false,
            height: 0,
            narrow: false,
            visible: true,
        }
    }
}
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Tracks(std::collections::BTreeMap<String, Lane>);
impl Tracks {
    fn from_session(s: &State) -> Self {
        Self(
            s.music
                .console
                .iter()
                .filter(|r| !r.master && (r.hidden || s.model.stacked_routes.contains(&r.id)))
                .map(|r| {
                    (
                        r.id.clone(),
                        Lane {
                            visible: !r.hidden,
                            stacked: s.model.stacked_routes.contains(&r.id),
                            ..Lane::default()
                        },
                    )
                })
                .collect(),
        )
    }
    pub fn inline(&self, id: &str, slot: &str) -> Option<&inline::Controls> {
        self.0.get(id)?.inserts.get(slot)
    }
    pub fn stacked(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|lane| lane.stacked)
    }
    pub fn fx_height(&self, route: &str, key: &fx_lane::Endpoint) -> f32 {
        self.0
            .get(route)
            .and_then(|l| l.fx_heights.get(&key.storage()))
            .map_or(fx_lane::H, |h| f32::from(*h))
    }
    pub fn automation(&self, id: &str) -> &[fx_lane::Endpoint] {
        self.0.get(id).map_or(&[], |l| l.automation.as_slice())
    }
    pub fn hidden(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|l| !l.visible)
    }
    pub fn narrow(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|l| l.narrow)
    }
    pub fn height(&self, id: &str) -> Option<u16> {
        self.0.get(id).map(|l| l.height).filter(|n| *n > 0)
    }
    fn read(path: &std::path::Path) -> io::Result<Option<Self>> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return Err(io::Error::other(crate::tr("Файл вида дорожек")));
        }
        let data: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        if !data.valid() {
            return Err(io::Error::other(crate::tr("Параметры дорожки")));
        }
        Ok(Some(data))
    }
    fn valid(&self) -> bool {
        !self.0.iter().any(|(id, v)| {
            id.len() > 128
                || v.inserts
                    .iter()
                    .any(|(slot, controls)| slot.is_empty() || slot.len() > 64 || !controls.valid())
                || v.fx_heights.len() > 2048
                || v.fx_heights
                    .iter()
                    .any(|(id, h)| id.len() > 72 || !(53..=768).contains(h))
                || v.automation.len() > 128
                || v.automation
                    .iter()
                    .any(|e| e.slot.len() > 64 || e.index > 65535)
                || (v.height != 0 && !(26..=768).contains(&v.height))
        })
    }
    fn save(&self, path: &std::path::Path) -> io::Result<()> {
        let mut f = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        let bytes = serde_json::to_vec_pretty(self)?;
        if !self.valid() {
            return Err(io::Error::other(crate::tr("Некорректный вид дорожек")));
        }
        if bytes.len() > 1024 * 1024 {
            return Err(io::Error::other(crate::tr(
                "Превышен размер файла вида дорожек",
            )));
        }
        f.write_all(&bytes)?;
        f.persist(path)?;
        Ok(())
    }
}
struct ViewStep {
    layout: Layout,
    tracks: Tracks,
    position: Option<presets::Position>,
}
#[derive(Default)]
pub(super) struct Views {
    pub current: Layout,
    pub tracks: Tracks,
    invalid_tracks: bool,
    presets: presets::Presets,
    past: Vec<ViewStep>,
    future: Vec<ViewStep>,
}
impl Views {
    pub fn commit(&mut self, old: Layout) {
        if old == self.current {
            return;
        }
        self.remember(old, self.tracks.clone());
    }
    fn remember(&mut self, old: Layout, tracks: Tracks) {
        if old == self.current && tracks == self.tracks {
            return;
        }
        self.remember_at(old, tracks, None);
    }
    fn remember_at(&mut self, layout: Layout, tracks: Tracks, position: Option<presets::Position>) {
        self.past.push(ViewStep {
            layout,
            tracks,
            position,
        });
        if self.past.len() > 64 {
            self.past.remove(0);
        }
        self.future.clear();
    }
    pub fn has_step(&self, redo: bool) -> bool {
        if redo {
            !self.future.is_empty()
        } else {
            !self.past.is_empty()
        }
    }
    #[cfg(test)]
    fn step(&mut self, redo: bool) -> bool {
        self.step_at(redo, Default::default()).is_ok()
    }
    fn step_at(
        &mut self,
        redo: bool,
        at: presets::Position,
    ) -> Result<Option<presets::Position>, String> {
        let (from, to) = if redo {
            (&mut self.future, &mut self.past)
        } else {
            (&mut self.past, &mut self.future)
        };
        let next = from.pop().ok_or(crate::tr("История вида пуста"))?;
        to.push(ViewStep {
            layout: std::mem::replace(&mut self.current, next.layout),
            tracks: std::mem::replace(&mut self.tracks, next.tracks),
            position: next.position.as_ref().map(|_| at),
        });
        Ok(next.position)
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edge {
    Width,
    List,
    Split,
    Side,
    Tray,
    Summary,
}
impl Edge {
    pub fn resize(self, mut p: Layout, dx: f32, dy: f32) -> Layout {
        let add = |value: u16, delta: f32, min, max| {
            (value as f32 + delta).round().clamp(min, max) as u16
        };
        match self {
            Self::Width => p.width = add(p.width, dx, 100., 196.),
            Self::List => p.list = add(p.list, dx, 164., 420.),
            Self::Side if p.regions && !p.video => {
                p.browser_width = Some(add(p.browser_width.unwrap_or(p.side), -dx, 216., 720.))
            }
            Self::Side => p.side = add(p.side, -dx, 216., 720.),
            Self::Split => p.dock = add(p.dock, if p.mixer_top { dy } else { -dy }, 172., 820.),
            Self::Summary => p.summary_height = add(p.summary_height, -dy, 21., 240.),
            Self::Tray => p.tray = add(p.tray, -dy, 110., 420.),
        }
        p
    }
}

// One moving viewport. The playhead, meters and timecode always use the latest engine sample.
#[derive(Default)]
pub(super) struct Camera {
    pub start: i64,
    pub base_span: Option<i64>,
    last: i64,
    span: i64,
    tween: Option<(Instant, i64, i64)>,
    anchor: Option<(i64, f64)>,
    manual: bool,
    rolling: bool,
}
impl Camera {
    pub fn span(&self) -> i64 {
        self.span.max(1)
    }
    pub fn moving(&self, follow: Follow) -> bool {
        self.tween.is_some() || (self.rolling && follow == Follow::Fixed)
    }
    pub fn anchor(&mut self, frame: i64, ratio: f64) {
        self.anchor = Some((frame, ratio));
    }
    pub fn scroll(&mut self, left: i64) {
        self.start = left.max(0);
        self.tween = None;
        self.manual = true;
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn update(
        &mut self,
        p: Layout,
        here: i64,
        total: i64,
        rolling: bool,
        now: Instant,
    ) -> (i64, i64, bool) {
        let span = (self.base_span.unwrap_or(total) / i64::from(p.zoom)).max(1);
        let span = if p.zoom_quarters == 0 {
            span
        } else {
            (span as f64 / (f64::from(p.zoom_quarters) / 4.).exp2())
                .round()
                .max(1.) as i64
        };
        let limit = (total - span).max(0);
        let clamp = |x: i64| x.clamp(0, limit);
        let jumped = (!rolling && here != self.last) || here.abs_diff(self.last) > span as u64 / 3;
        let zoomed = self.span != span;
        if jumped || rolling && !self.rolling || zoomed {
            self.manual = false;
        }
        self.span = span;
        self.rolling = rolling;
        self.last = here;
        // Leave room for a blank tail on manual pan even when the session fits.
        let pan = |x: i64| x.clamp(0, (total - (span / 12).max(1)).max(limit));
        self.start = if self.manual {
            pan(self.start)
        } else {
            clamp(self.start)
        };
        if p.follow != Follow::Smooth || p.reduced {
            self.tween = None;
        }
        let outside = here < self.start || here >= self.start + span;
        if zoomed {
            self.start = clamp(here - span / 3);
            self.tween = None;
        }
        if let Some((frame, ratio)) = self.anchor.take() {
            self.scroll(pan(frame - (span as f64 * ratio).round() as i64));
        }
        if !self.manual {
            match p.follow {
                Follow::Off => (),
                Follow::Fixed => self.start = clamp(here - span / 2),
                Follow::Page => {
                    if outside {
                        self.start = clamp(here / span * span);
                    }
                }
                Follow::Smooth => {
                    let retarget = jumped && self.tween.is_some();
                    if jumped {
                        self.tween = None;
                    }
                    if self.tween.is_none()
                        && (outside || retarget || (rolling && here - self.start >= span * 4 / 5))
                    {
                        let dest = clamp(here - if jumped { span / 2 } else { span / 5 });
                        if p.reduced {
                            self.start = dest;
                        } else if dest != self.start {
                            self.tween = Some((now, self.start, dest));
                        }
                    }
                    if let Some((at, a, b)) = self.tween {
                        let t = (now.saturating_duration_since(at).as_secs_f64() / 0.26).min(1.);
                        self.start =
                            clamp(a + ((b - a) as f64 * t * t * (3. - 2. * t)).round() as i64);
                        if t >= 1. {
                            self.tween = None;
                        }
                    }
                }
            }
        }
        (self.start, span, self.tween.is_some())
    }
}

use super::*;
impl Live {
    pub(super) fn load_view(&mut self, s: &State) {
        self.load_presets(s);
        self.selected = s
            .music
            .console
            .iter()
            .find(|r| !r.hidden && !r.bus)
            .or_else(|| s.music.console.first())
            .map(|r| r.id.clone())
            .unwrap_or_default();
        self.views.tracks = match Tracks::read(&s.model.file.with_extension("gpui-tracks.json")) {
            Ok(Some(mut t)) => {
                t.0.retain(|id, _| s.music.console.iter().any(|r| r.id == *id && !r.master));
                t
            }
            Ok(None) => Tracks::from_session(s),
            Err(_) => {
                self.views.invalid_tracks = true;
                self.status =
                    crate::tr("Не удалось загрузить вид дорожек · Ctrl+0 для сброса").into();
                Tracks::from_session(s)
            }
        };
        if self.views.tracks.hidden(&self.selected)
            && let Some(track) = s
                .music
                .console
                .iter()
                .find(|r| !r.master && !r.foldback && !self.views.tracks.hidden(&r.id))
        {
            self.selected = track.id.clone();
        }
        let music = !s.music.clips.is_empty();
        let mut p = self.saved.unwrap_or_default();
        if self.saved.is_none()
            && self.cinema()
            && (self.video.is_some() || s.film.is_some() || s.cues.is_some())
        {
            p.cinema_layout();
        }
        if self.saved.is_none() && music && s.cues.is_none() && s.regions.is_empty() {
            p.page = Page::Piano;
        }
        if s.film.is_some() && self.saved.is_none() {
            p.ruler = true;
            p.video = true;
        }
        if !music && p.page == Page::Piano {
            p.page = Page::Editor;
        }
        self.roll.enabled = p.page == Page::Piano;
        self.views.current = p;
    }
    pub(super) fn save_tracks(&mut self) {
        self.scroll.remeasure();
        if self.views.invalid_tracks {
            self.status = crate::tr("Вид дорожек повреждён · Ctrl+0 для сброса").into();
        } else if let Some(s) = &self.state
            && let Err(e) = self
                .views
                .tracks
                .save(&s.model.file.with_extension("gpui-tracks.json"))
        {
            self.status = crate::i18n::message(
                "Не удалось сохранить вид дорожек · {e}",
                &[format_args!("{e}")],
            );
        }
    }
    fn reported_lanes(&self) -> std::borrow::Cow<'_, Tracks> {
        if let Some(t) = self.knobs.transient.as_ref()
            && self.views.current.follow_knob
        {
            let mut shown = self.views.tracks.clone();
            let lane = shown.0.entry(t.route.clone()).or_default();
            if !lane.automation.contains(&t.key) && lane.automation.len() < 128 {
                lane.automation.push(t.key.clone());
            }
            return std::borrow::Cow::Owned(shown);
        }
        std::borrow::Cow::Borrowed(&self.views.tracks)
    }
    pub(super) fn channel_view(&mut self, id: &str, change: impl FnOnce(&mut Lane)) {
        let prev = self.views.tracks.clone();
        let lane = self.views.tracks.0.entry(id.to_owned()).or_default();
        change(lane);
        if *lane == Lane::default() {
            self.views.tracks.0.remove(id);
        }
        if prev != self.views.tracks {
            self.views.remember(self.views.current, prev);
            self.save_tracks();
        }
    }
    pub(super) fn step_lane_height(&mut self, grow: bool) {
        let Some(s) = self.state.as_ref() else { return };
        let prev = self.views.tracks.clone();
        let p = self.views.current;
        for id in self.marked_lanes() {
            if !s.music.console.iter().any(|r| r.id == id && !r.master) {
                continue;
            }
            let current = self.views.tracks.height(&id).unwrap_or_else(|| {
                if p.timing.heights {
                    s.model.route_heights.get(&id).map_or(53, |h| {
                        (f32::from(*h) / self.factor).round().clamp(26., 768.) as u16
                    })
                } else {
                    p.height
                }
            });
            let new = if grow {
                (current + 20).min(768)
            } else {
                current.saturating_sub(20).max(26)
            };
            if new != current {
                self.views.tracks.0.entry(id).or_default().height = new;
            }
        }
        if prev != self.views.tracks {
            self.views.remember(p, prev);
            self.save_tracks();
        }
    }
    pub(super) fn track_height(&mut self, height: u16) {
        let prev = self.views.tracks.clone();
        for id in self.marked_lanes() {
            if self
                .state
                .as_ref()
                .is_some_and(|s| s.music.console.iter().any(|r| r.id == id && !r.master))
            {
                let lane = self.views.tracks.0.entry(id.clone()).or_default();
                lane.height = height;
                if *lane == Lane::default() {
                    self.views.tracks.0.remove(&id);
                }
            }
        }
        if prev != self.views.tracks {
            self.views.remember(self.views.current, prev);
            self.save_tracks();
        }
    }
    pub(super) fn hide_selection(&mut self) {
        let Some(s) = self.state.as_ref() else { return };
        let prev = self.views.tracks.clone();
        let ids = self.marked_lanes();
        for r in s
            .music
            .console
            .iter()
            .filter(|r| !r.master && ids.contains(&r.id))
        {
            self.views.tracks.0.entry(r.id.clone()).or_default().visible = false;
        }
        if prev != self.views.tracks {
            self.views.remember(self.views.current, prev);
            self.save_tracks();
        }
    }
    pub(super) fn fit_selection(&mut self) {
        let Some(s) = self.state.as_ref() else { return };
        let ids = self.lane_ids(s);
        let Some(first) = ids.iter().position(|k| self.selected_lane(k)) else {
            return;
        };
        let last = ids
            .iter()
            .rposition(|k| self.selected_lane(k))
            .unwrap_or(first);
        let mut available = f32::from(self.scroll.viewport_bounds().size.height);
        let mut count = 0;
        for (i, id) in ids[first..=last].iter().enumerate() {
            let bounds = self.scroll.bounds_for_item(first + i);
            let base = self
                .views
                .tracks
                .height(id)
                .map(f32::from)
                .unwrap_or_else(|| {
                    if self.views.current.timing.heights {
                        s.model
                            .route_heights
                            .get(id)
                            .map_or(53., |h| f32::from(*h) / self.factor)
                    } else {
                        self.views.current.height as f32
                    }
                });
            let h = bounds.map_or(base, |b| f32::from(b.size.height));
            if self.selected_lane(id) && s.music.console.iter().any(|r| r.id == *id && !r.master) {
                count += 1;
                available -= (h - base).max(0.);
            } else {
                available -= h;
            }
        }
        if count == 0 {
            return;
        }
        self.track_height((available / count as f32).floor().clamp(26., 768.) as u16);
        self.reveal_lane.set(Some(ids[first].clone()));
    }
    pub(super) fn reveal_all(&mut self) {
        let prev = self.views.tracks.clone();
        self.views.tracks.0.retain(|_, l| {
            l.visible = true;
            *l != Lane::default()
        });
        if prev != self.views.tracks {
            self.views.remember(self.views.current, prev);
            self.save_tracks();
        }
    }
    pub(super) fn save_view(&mut self) {
        if !self.views.current.follow_knob && self.knobs.transient.take().is_some() {
            self.scroll.remeasure();
        }
        self.roll.enabled = self.views.current.page == Page::Piano;
        if self.block_save {
            self.status = crate::tr(
                "Настройки вида повреждены. Ctrl+0 для сброса и возобновления сохранения",
            )
            .into();
        } else if let Err(e) = self.views.current.save() {
            self.status =
                crate::i18n::message("Не удалось сохранить вид · {e}", &[format_args!("{e}")]);
        }
    }
    pub(super) fn change(&mut self, f: impl FnOnce(&mut Layout)) {
        let old = self.views.current;
        f(&mut self.views.current);
        self.views.commit(old);
        if old != self.views.current {
            if old.height != self.views.current.height
                || old.timing.heights != self.views.current.timing.heights
                || old.timing.master != self.views.current.timing.master
            {
                self.scroll.remeasure();
            }
            if old.zoom != self.views.current.zoom
                || old.zoom_quarters != self.views.current.zoom_quarters
                || old.timing.samples_per_pixel != self.views.current.timing.samples_per_pixel
            {
                self.last_zoom = Some(navigation::Snapshot::new(old, self.camera.start));
            }
            if old.timing.samples_per_pixel != self.views.current.timing.samples_per_pixel
                || old.follow != self.views.current.follow
                || old.zoom != self.views.current.zoom
                || old.zoom_quarters != self.views.current.zoom_quarters
            {
                self.camera.reset();
            }
            self.save_view();
        }
        self.menu = None;
        self.floating = None;
    }
    pub(super) fn show(&mut self, page: Page) {
        if page == Page::Piano && self.state.as_ref().is_none_or(|s| s.music.clips.is_empty()) {
            self.status = crate::tr("В проекте нет MIDI-регионов").into();
            return;
        }
        let bottom = self.cinema() && page == Page::Split && !self.views.current.mixer_top;
        self.change(|p| {
            if bottom {
                p.bottom_mixer(true)
            } else {
                p.page = page
            }
        });
    }
    pub(super) fn toggle_devices(&mut self) {
        let small = self.dimensions.1 < 701. || self.cinema();
        self.change(|p| {
            if !matches!(p.page, Page::Editor | Page::Mixer | Page::Split)
                || (p.page == Page::Split && small)
            {
                p.page = Page::Editor;
                p.devices = true;
            } else {
                p.devices = !p.devices;
            }
        });
    }
    pub(super) fn toggle_video(&mut self) {
        let back = self.float.is_none();
        self.change(|p| {
            if back && !matches!(p.page, Page::Editor | Page::Split) {
                p.page = Page::Editor;
                p.video = true;
            } else {
                p.video = !p.video;
            }
        });
    }
    pub(super) fn zoom(&mut self, step: i32) {
        if step == 0 {
            self.change(|p| {
                p.timing.samples_per_pixel = 0;
                p.zoom_quarters = 0;
                p.zoom = 1;
            });
            self.camera.scroll(0);
        } else if let Some(scale) = self.last_timeline {
            let x = self
                .pointer
                .filter(|p| {
                    let b = self.scroll.viewport_bounds();
                    p.y >= b.top() && p.y < b.bottom()
                })
                .map(|p| p.x);
            self.zoom_at(scale, step * 4, x);
        }
    }
    pub(super) fn lane_ids(&self, s: &State) -> Vec<String> {
        let console = &s.music.console;
        // The mixer docks the master at the right. The editor follows
        // presentation order even when a new track precedes the master.
        let mut visible: Vec<_> = console
            .iter()
            .filter(|r| !r.foldback)
            .filter(|r| {
                if r.master {
                    self.views.current.timing.master
                } else {
                    !self.views.tracks.hidden(&r.id)
                }
            })
            .collect();
        visible.sort_by_key(|r| r.order);
        visible.into_iter().map(|r| r.id.clone()).collect()
    }
    pub(super) fn choose(&mut self, route: &str) {
        if self.selected != route {
            self.host.scroll.set_offset(point(px(0.), px(0.)));
            self.edit.clear();
        }
        self.selected = route.into();
        if let Some(s) = &self.state
            && let Some(i) = self.lane_ids(s).iter().position(|id| id == route)
            && i < self.scroll.item_count()
        {
            self.scroll.scroll_to_reveal_item(i);
        }
    }
    pub(super) fn set_edit_mode(&mut self, mode: &str) -> Result<(), String> {
        let ripple = match mode {
            "slide" | "lock" => Ripple::Off,
            "ripple" => Ripple::Selected,
            "ripple_audio" => Ripple::Audio,
            "interview" => Ripple::Interview,
            _ => return Err(crate::tr("Режим монтажа").into()),
        };
        self.change(|p| {
            p.lock_time = mode == "lock";
            p.ripple = ripple;
        });
        Ok(())
    }
    pub(super) fn workspace(&mut self, id: &str, a: Value) -> Result<Value, String> {
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        let revision = s.snap.version.revision;
        match id {
            "workspace.status" => (),
            "workspace.review" => return Ok(self.review_context(s)),
            "workspace.metering" => self.set_meter_options(a)?,
            "workspace.loudness_view" => self.configure_measurements(&a)?,
            "workspace.spectral_view" => self.configure_compare(&a)?,
            "workspace.rta" => self.rta.configure(&a, s)?,
            "workspace.rta_frame" => return self.rta.data(),
            "workspace.keyboard"
            | "workspace.key"
            | "workspace.key_control"
            | "workspace.key_panic" => self.keys.command(id, &a, s, &self.tx)?,
            "workspace.step_entry" => self.step_command(&a)?,
            "workspace.piano_selection" => {
                self.roll
                    .piano_select(&a, s, self.gesture.is_some() || self.waiting)?
            }
            "workspace.midi_log" => self.midi_log.configure(&a, s)?,
            "workspace.midi_view" => self.midi_log.filter(&a)?,
            "workspace.midi_events" => return self.midi_log.events(),
            "workspace.midi_clear" => self.midi_log.clear(),
            "workspace.recorder" => self.recorder.configure(s, self.views.current.page, &a)?,
            "workspace.input_levels" => {
                return self
                    .recorder
                    .frame(s, self.views.current.page, &self.record_targets);
            }
            "workspace.reset_inputs" => self.recorder.reset(self.views.current.page)?,
            "workspace.plugin_response" => self.configure_response(&a)?,
            "workspace.response_frame" => return self.probe.frame(&a),
            "workspace.plugin_load" => self.loads.configure(&a)?,
            "workspace.load_frame" => return self.loads.frame(s),
            "workspace.reset_load" => self
                .loads
                .clear(s, a["slot"].as_str().ok_or(crate::tr("Нужен ID вставки"))?)?,
            "workspace.big_clock" => self.set_big_clock(
                serde_json::from_value(a["mode"].clone())
                    .map_err(|_| crate::tr("Формат счётчика"))?,
            ),
            "workspace.window" => {
                let visible = a["visible"].as_bool().ok_or(crate::tr("Состояние окна"))?;
                match a["name"].as_str() {
                    Some("clock") => self.big_clock.visible = visible,
                    Some("transport") => self.transport_pad.visible = visible,
                    Some("locations") => self.locations.visible = visible,
                    _ => return Err(crate::tr("Нет такого окна").into()),
                }
            }
            "workspace.meterbridge" => {
                self.meterbridge.visible = a["visible"]
                    .as_bool()
                    .ok_or(crate::tr("Показывать панель?"))?
            }
            "workspace.region_line" => self.remote_region_line(&a)?,
            "workspace.bindings" => return Ok(self.views.current.bindings.list(revision)),
            "workspace.bind" => self.bind_key(&a)?,
            "workspace.browser" => self.set_browser(&a)?,
            "workspace.show" => {
                let page: Page =
                    serde_json::from_value(a["page"].clone()).map_err(|_| crate::tr("Нет вида"))?;
                if page == Page::Piano && s.music.clips.is_empty() {
                    return Err(crate::tr("Нет нот").into());
                }
                self.show(page);
            }
            "workspace.nudge" => {
                let unit = serde_json::from_value(a["unit"].clone())
                    .map_err(|_| crate::tr("Единица шага"))?;
                let n = a["samples"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or(crate::tr("Шаг"))?;
                self.change(|p| {
                    p.timing.nudge = n;
                    p.timing.nudge_unit = unit
                });
            }
            "workspace.grid" => {
                let grid: rulers::Grid =
                    serde_json::from_value(a["grid"].clone()).map_err(|_| crate::tr("Сетка"))?;
                if !s.music.simple && grid.musical() {
                    return Err(crate::tr("Нужна постоянная карта темпа и размера").into());
                }
                self.change(|p| {
                    p.timing.grid = grid;
                    p.timing.snap = a["snap"] == true;
                });
            }
            "workspace.editor_view" => {
                let n = a["slot"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or(crate::tr("Номер вида"))?;
                self.editor_view(
                    n,
                    a["action"]
                        .as_str()
                        .ok_or(crate::tr("Действие с видом редактора"))?,
                )?;
            }
            "workspace.summary_height" => {
                let h = a["height"]
                    .as_u64()
                    .filter(|h| (21..=240).contains(h))
                    .ok_or(crate::tr("Высота обзора от 21 до 240"))?;
                self.change(|p| p.summary_height = h as u16);
            }
            "workspace.foldback_view" => {
                let route = a["route"]
                    .as_str()
                    .ok_or(crate::tr("Нужна шина сценических мониторов"))?;
                if !s.music.console.iter().any(|r| r.foldback && r.id == route) {
                    return Err(crate::tr("Нет такой шины сценических мониторов").into());
                }
                let show = a["enabled"]
                    .as_bool()
                    .ok_or(crate::tr("Показывать посылы?"))?;
                self.foldback.select(route, show);
            }
            "workspace.mini_timeline" => {
                let seconds = a["seconds"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| overview::SPANS.contains(n))
                    .ok_or(crate::tr("Интервал навигационной шкалы"))?;
                self.change(|p| p.mini_seconds = seconds);
            }
            "workspace.zoom_focus" => {
                let mode: navigation::Focus = serde_json::from_value(a["mode"].clone())
                    .map_err(|_| crate::tr("Фокус масштабирования"))?;
                self.change(|p| p.zoom_focus = mode);
            }
            "workspace.navigate" => {
                self.navigate(a["action"].as_str().ok_or(crate::tr("Направление"))?)?
            }
            "workspace.resolution" => {
                let n = a["samples"]
                    .as_u64()
                    .filter(|x| *x <= 1048576)
                    .ok_or(crate::tr("Масштаб"))?;
                self.change(|p| {
                    p.timing.samples_per_pixel = n as u32;
                    p.zoom = 1;
                    p.zoom_quarters = 0;
                });
            }
            "workspace.theme" => {
                let theme = serde_json::from_value(a["theme"].clone())
                    .map_err(|_| crate::tr("Цветовая схема"))?;
                self.change(|p| p.theme = theme)
            }
            "workspace.clock" => {
                let mode =
                    serde_json::from_value(a["mode"].clone()).map_err(|_| crate::tr("Часы"))?;
                self.change(|p| p.timing.clocks[usize::from(a["secondary"] == true)] = mode);
            }
            "workspace.panel" => {
                let panel = a["panel"].as_str().ok_or(crate::tr("Панель"))?;
                let mut timing = self.views.current.timing;
                timing.set(panel, a["enabled"] == true);
                if !timing.valid() {
                    return Err(crate::tr("Оставьте хотя бы одну линейку").into());
                }
                self.change(|p| {
                    p.timing = timing;
                    let enabled = a["enabled"] == true;
                    match a["panel"].as_str() {
                        Some("tab_editor") => p.tabs.editor = enabled,
                        Some("tab_mixer") => p.tabs.mixer = enabled,
                        Some("tab_recorder") => p.tabs.recorder = enabled,
                        Some("tab_cues") => p.tabs.cues = enabled,
                        Some("tab_piano") => p.tabs.piano = enabled,
                        Some("classic_header") => p.tabs.classic = enabled,
                        Some("bottom_mixer") => p.bottom_mixer(enabled),
                        Some("strip") => p.strip = enabled,
                        Some("routes") => p.routes = enabled,
                        Some("devices") => p.devices = enabled,
                        Some("fit_chain") => p.fit_chain = enabled,
                        Some("cue_tools") => p.cue_tools = enabled,
                        Some("selection_tips") => p.hide_tips = !enabled,
                        Some("clip_tools") => p.clip_tools = enabled,
                        Some("summary") => p.hide_summary = !enabled,
                        Some("vertical_summary") => p.vertical_summary = enabled,
                        Some("regions") => p.regions = enabled,
                        Some("video") => p.video = enabled,
                        Some("ruler") => p.ruler = enabled,
                        _ => (),
                    }
                })
            }
            "workspace.lane" => {
                let route = a["route"].as_str().ok_or(crate::tr("Нет канала"))?;
                if !s.music.console.iter().any(|r| r.id == route && !r.master) {
                    return Err(crate::tr("Нет такой дорожки").into());
                }
                let lane: Lane = serde_json::from_value(
                    json!({"height":a["height"],"narrow":a["narrow"],"visible":a["visible"]}),
                )
                .map_err(|_| crate::tr("Вид дорожки"))?;
                if lane.height != 0 && !(26..=768).contains(&lane.height) {
                    return Err(crate::tr("Высота от 26 до 768 либо 0").into());
                }
                self.channel_view(route, |l| {
                    l.height = lane.height;
                    l.narrow = lane.narrow;
                    l.visible = lane.visible;
                });
            }
            "workspace.layers" => {
                let route = a["route"].as_str().ok_or(crate::tr("Нет канала"))?;
                if !s.model.tracks.iter().any(|t| t.id == route) {
                    return Err(crate::tr("Нужна звуковая дорожка").into());
                }
                let stacked = match a["mode"].as_str() {
                    Some("stacked") => true,
                    Some("overlaid") => false,
                    _ => return Err(crate::tr("Неизвестный вид слоёв").into()),
                };
                self.channel_view(route, |l| l.stacked = stacked);
            }
            "workspace.fx_waves" => {
                let enabled = a["enabled"].as_bool().ok_or("enabled")?;
                self.change(|p| p.hide_fx_waves = !enabled)
            }
            "workspace.wave_style" => {
                let rectified = a["rectified"].as_bool().ok_or("rectified")?;
                let zero = a["zero"].as_bool().ok_or("zero")?;
                let processed = a["processed"].as_bool().ok_or("processed")?;
                self.change(|p| {
                    p.rectified = rectified;
                    p.hide_zero = !zero;
                    p.raw_wave = !processed;
                })
            }
            "workspace.waveform" => {
                let mag = a["gain"].as_u64().ok_or("gain")?;
                if !matches!(mag, 1 | 2 | 4 | 8) {
                    return Err(crate::tr("Масштаб волны 1, 2, 4 или 8").into());
                }
                let power = a["zoom_power"]
                    .as_u64()
                    .filter(|n| *n <= 30)
                    .ok_or("zoom_power")?;
                self.change(|p| {
                    p.wave = mag as u16;
                    p.zoom = 1 << power;
                    p.zoom_quarters = 0;
                    p.log_wave = a["log"] == true;
                    p.rms = a["rms"] == true;
                })
            }
            "workspace.follow" => {
                let mode: Follow = serde_json::from_value(a["mode"].clone())
                    .map_err(|_| crate::tr("Неверный режим"))?;
                self.change(|p| {
                    p.follow = mode;
                    p.reduced = a["reduced"] == true;
                });
            }
            "workspace.reset" => {
                let prev = std::mem::replace(&mut self.views.tracks, Tracks::from_session(s));
                let old = std::mem::take(&mut self.views.current);
                self.views.current.bindings = old.bindings;
                self.views.remember(old, prev);
                self.views.invalid_tracks = false;
                self.block_save = false;
                self.menu = None;
                self.status = crate::tr("Стандартный вид").into();
                self.save_view();
                self.save_tracks();
                self.camera.reset();
                self.folded.clear();
            }
            "workspace.history" => {
                let at = self.editor_position();
                let target = self.views.step_at(a["redo"] == true, at)?;
                self.camera.reset();
                self.save_view();
                self.save_tracks();
                if let Some(target) = target {
                    target.restore(self);
                }
            }
            "workspace.record_lead" => {
                let lead = serde_json::from_value(a["lead"].clone())
                    .map_err(|_| crate::tr("Нет такой длины предпуска"))?;
                self.change(|p| p.record_lead = lead);
            }
            "workspace.record_target" => {
                let route = a["route"].as_str().ok_or(crate::tr("Канал"))?;
                self.set_take_target(route)?;
            }
            "workspace.record_targets" => {
                self.set_take_targets(
                    serde_json::from_value(a["tracks"].clone())
                        .map_err(|_| crate::tr("Нужен список дорожек"))?,
                )?;
            }
            "workspace.automation" => {
                self.automation_set(
                    a["route"].as_str().ok_or(crate::tr("Канал"))?,
                    a["mode"].as_str().ok_or(crate::tr("Набор полос"))?,
                )?;
            }
            "workspace.fx_height" => {
                let route = a["route"].as_str().ok_or(crate::tr("Канал"))?;
                let key = fx_lane::Endpoint {
                    slot: a["slot"].as_str().ok_or(crate::tr("Вставка"))?.into(),
                    index: a["index"].as_u64().ok_or(crate::tr("Параметр"))? as u32,
                };
                if !self.shown_lanes(route).contains(&key) {
                    return Err(crate::tr("Откройте полосу автоматизации").into());
                }
                let h = a["height"]
                    .as_u64()
                    .filter(|h| (53..=768).contains(h))
                    .ok_or(crate::tr("Высота от 53 до 768"))?;
                self.channel_view(route, |l| l.set_fx_height(key.storage(), h as u16));
            }
            "workspace.fx_lane" => {
                let route = a["route"].as_str().ok_or(crate::tr("Канал"))?;
                let key = fx_lane::Endpoint {
                    slot: a["slot"].as_str().ok_or(crate::tr("Эффект"))?.into(),
                    index: a["index"].as_u64().ok_or(crate::tr("Регулятор"))? as u32,
                };
                self.show_fx_lane(route, key, a["enabled"] == true)?;
            }
            "workspace.touch_knob" => {
                self.touched_lane(
                    a["route"].as_str().ok_or(crate::tr("Канал"))?,
                    a["slot"].as_str().ok_or(crate::tr("Плагин"))?,
                    a["index"].as_u64().ok_or(crate::tr("Регулятор"))? as u32,
                )?;
            }
            "workspace.pin_edited" => self.change(|p| p.pin_edited = a["enabled"] == true),
            "workspace.follow_knob" => {
                self.change(|p| p.follow_knob = a["enabled"] == true);
            }
            "workspace.connections" | "workspace.midi_connections" => {
                let grid = if a["enabled"] == true {
                    Some(connections::Grid::from_args(
                        s,
                        &a,
                        id == "workspace.midi_connections",
                    )?)
                } else {
                    None
                };
                self.connections(grid);
            }
            "workspace.track_layout" => {
                let mode = a["mode"].as_str().ok_or(crate::tr("Нет операции"))?;
                if !s
                    .music
                    .console
                    .iter()
                    .any(|r| !r.master && self.selected_lane(&r.id))
                {
                    return Err(crate::tr("Выберите дорожку или шину").into());
                }
                match mode {
                    "hide" => self.hide_selection(),
                    "grow" | "shrink" => self.step_lane_height(mode == "grow"),
                    "fit"
                        if matches!(self.views.current.page, Page::Editor | Page::Split)
                            && self.lane_ids(s).iter().any(|id| self.selected_lane(id)) =>
                    {
                        self.fit_selection()
                    }
                    "reset" => self.track_height(0),
                    _ => {
                        return Err(crate::tr("Проверьте вид редактора и выбранные дорожки").into());
                    }
                }
            }
            "workspace.find_route" => self.find_route(
                a["query"].as_str().ok_or(crate::tr("Имя"))?,
                a["row"].as_u64().ok_or(crate::tr("Строка"))? as usize,
                a["action"].as_str().ok_or(crate::tr("Действие"))?,
            )?,
            "workspace.inline_controls" => self.configure_inline(
                a["route"].as_str().ok_or(crate::tr("Нет канала"))?,
                a["slot"].as_str().ok_or(crate::tr("Нет вставки"))?,
                inline::Controls {
                    display: a["display"]
                        .as_bool()
                        .ok_or(crate::tr("Нет состояния дисплея"))?,
                    ports: serde_json::from_value(a["ports"].clone())
                        .map_err(|_| crate::tr("Нет списка регуляторов"))?,
                },
            )?,
            "workspace.editor_mode" => self.editor_mode(&a)?,
            "workspace.embedded_chain" => {
                self.show_chain(
                    a["route"].as_str().ok_or(crate::tr("Канал"))?,
                    a["enabled"].as_bool().ok_or(crate::tr("Нет состояния"))?,
                )?;
            }
            "workspace.plugin_keyboard" => self.host.set_keyboard(
                a["route"].as_str().ok_or(crate::tr("Канал"))?,
                a["slot"].as_str().ok_or(crate::tr("Вставка"))?,
                a["enabled"]
                    .as_bool()
                    .ok_or(crate::tr("Режим клавиатуры"))?,
            )?,
            "workspace.embedded_editor" => {
                let r = a["route"].as_str().ok_or(crate::tr("Канал"))?;
                let id = a["slot"].as_str().ok_or(crate::tr("Вставка"))?;
                if a["enabled"] == true {
                    self.rack_open(r, id, false)?;
                } else if self.host.is(r, id) {
                    self.native_editor(r, id, false)?;
                }
            }
            "workspace.native_editor" => {
                self.native_editor(
                    a["route"].as_str().ok_or(crate::tr("Канал"))?,
                    a["slot"].as_str().ok_or(crate::tr("Вставка"))?,
                    a["enabled"] == true,
                )?;
            }
            "workspace.plugin" => {
                let route = a["route"].as_str().ok_or(crate::tr("Канал"))?;
                let slot = a["slot"].as_str().ok_or(crate::tr("Вставка"))?;
                let query = a["query"].as_str().ok_or(crate::tr("Фильтр"))?;
                if a["enabled"] == true {
                    self.open_panel(route, slot, query)?;
                } else if !self.close_panel(route, slot) {
                    return Err(crate::tr("Эта вставка не открыта").into());
                }
            }
            "workspace.plugin_manager" => self.configure_manager(&a)?,
            "workspace.hidden_plugin" | "workspace.favorite" => {
                let fx = s
                    .music
                    .effects
                    .iter()
                    .find(|e| e.uri == a["uri"])
                    .ok_or(crate::tr("Эффект отсутствует"))?;
                let key = fx.key;
                let show = a["enabled"].as_bool().ok_or(crate::tr("Состояние"))?;
                self.change(|p| p.set_plugin_flag(key, id == "workspace.hidden_plugin", show));
            }
            "workspace.edit_point" => {
                let head = match a["source"].as_str() {
                    Some("playhead") => true,
                    Some("mouse") => false,
                    _ => return Err(crate::tr("Точка правки").into()),
                };
                self.change(|p| p.edit_at_head = head);
            }
            "workspace.keymap" => {
                let lab = match a["profile"].as_str() {
                    Some("lab") => true,
                    Some("ardour") => false,
                    _ => return Err(crate::tr("Профиль клавиш").into()),
                };
                self.change(|p| p.lab_keys = lab);
            }
            "workspace.edit_mode" => {
                self.set_edit_mode(a["mode"].as_str().ok_or(crate::tr("Режим монтажа"))?)?;
            }
            "workspace.tool" => {
                self.set_tool(a["mode"].as_str().ok_or(crate::tr("Нет инструмента"))?)?
            }
            "workspace.selection_history" => self.selection_step(a["redo"] == true)?,
            "workspace.selection_action" => {
                self.select_lanes(a["action"].as_str().ok_or(crate::tr("Нет действия"))?)?
            }
            "workspace.select_xrun" => {
                let forward = a["forward"]
                    .as_bool()
                    .ok_or(crate::tr("Направление перехода"))?;
                let frame = self.select_xrun(forward)?;
                return Ok(
                    json!({"revision":revision, "frame":frame, "regions":self.edit.objects()}),
                );
            }
            "workspace.select_objects" => {
                let ids = serde_json::from_value(a["regions"].clone())
                    .map_err(|_| crate::tr("Нужны ID регионов"))?;
                self.select_objects(ids)?;
            }
            "workspace.cue_tail" => {
                let n = a["ms"]
                    .as_u64()
                    .filter(|n| *n <= 30000)
                    .ok_or(crate::tr("Отступ после реплики не более 30 с"))?;
                self.change(|p| p.cue_tail = n as u32);
            }
            "workspace.cue_select" => {
                let first = a["first"].as_u64().ok_or("first")? as usize;
                let count = a["count"].as_u64().ok_or("count")? as usize;
                self.select_dialogue(first, count)?;
            }
            "workspace.time_selection" => self.timeline_span(
                a["start"].as_i64().ok_or("start")?,
                a["end"].as_i64().ok_or("end")?,
            )?,
            "workspace.select_ranges" => {
                if self.gesture.is_some() {
                    return Err(crate::tr("Завершите жест").into());
                }
                let tracks: Vec<String> = serde_json::from_value(a["tracks"].clone())
                    .map_err(|_| crate::tr("Дорожки"))?;
                let spans: Vec<(i64, i64)> = serde_json::from_value(a["ranges"].clone())
                    .map_err(|_| crate::tr("Интервалы"))?;
                let mut ids = self.lane_ids(s);
                ids.retain(|id| tracks.contains(id));
                if ids.len() != tracks.len()
                    || ids.is_empty()
                    || ids.len() > 256
                    || spans.is_empty()
                    || spans.len() > 128
                    || spans
                        .iter()
                        .any(|&(a, b)| a < 0 || b <= a || b > s.snap.session.end)
                {
                    return Err(crate::tr("Проверьте границы времени и видимость дорожек").into());
                }
                let previous = (self.selected.clone(), self.edit.clone());
                self.choose(&ids[0]);
                self.set_tool("range")?;
                let focus = spans[0].0;
                self.edit.set_intervals(ids, spans, focus);
                self.selection_checkpoint(previous);
            }
            "workspace.range" => {
                let route = a["route"].as_str().ok_or(crate::tr("Нет канала"))?;
                if !s.music.console.iter().any(|r| r.id == route) {
                    return Err(crate::tr("Неизвестный канал").into());
                }
                let bound = |k: &str| {
                    a[k].as_i64()
                        .filter(|v| (0..=s.snap.session.end).contains(v))
                        .ok_or(crate::tr("Граница за пределами сессии"))
                };
                let (start, end) = (bound("start")?, bound("end")?);
                let previous = (self.selected.clone(), self.edit.clone());
                self.choose(route);
                self.edit.set_range(start, end);
                self.selection_checkpoint(previous);
            }
            "workspace.select" => {
                let route = a["route"].as_str().ok_or(crate::tr("Нет канала"))?;
                if !s.music.console.iter().any(|r| r.id == route) {
                    return Err(crate::tr("Неизвестный канал").into());
                }
                self.choose(route);
            }
            _ => return Err(crate::tr("Нет команды вида").into()),
        }
        self.refresh_browser();
        let mut info = json!({"revision":revision,"browser":self.browser.status(self.views.current),"layout":self.views.current,"selected":self.selected,"start":self.camera.start,
            "finder":self.finder_status(),"previous_zoom":self.last_zoom,
                        "editor_mode": self.state.as_ref().map(|s|self.views.current.editors.status(s)),
            "preferences":self.preferences,"snapshot_dialog":self.version_dialog.as_ref().map(|d|d.status()),"master_peak_db":self.state.as_ref().and_then(|s|s.snap.session.transport.master_peak_db),"export_dialog":self.export_dialog.as_ref().map(|d|d.status(self.state.as_deref())),"export_busy":self.waiting || self.state.as_ref().is_some_and(|s|s.snap.session.transport.exporting()),"new_channels":self.channels.as_ref().map(|d|d.status()),"record_target":self.record_targets.first().map_or("",String::as_str),"plugin":self.inspector.as_ref().map(|p|p.status()),"menu":self.menu,"menu_path":self.menu.map(|_|self.menus.path.as_slice()),"scroll_row":self.scroll.logical_scroll_top().item_ix,"scroll_offset": f32::from(self.scroll.logical_scroll_top().offset_in_item), "favorites":self.state.as_ref().map(|s|s.music.effects.iter().filter(|e|self.views.current.favorite(e.key)).map(|e|&e.uri).collect::<Vec<_>>()),"edit_point":if self.views.current.edit_at_head{"playhead"}else{"mouse"},"keymap":if self.views.current.lab_keys{"lab"}else{"ardour"},"edit_mode":if self.views.current.lock_time{"lock"}else{self.views.current.ripple.key()},"edit":self.edit.status(),"selection":{"regions":self.edit.objects(),"tracks":self.marked_lanes(),"ranges":self.edit.spans(),"undo":self.selections.can_undo(),"redo":self.selections.can_redo()},"fade_preview":self.fade_preview(),"lanes":self.reported_lanes(),"probe":self.waves.probe(),"waveforms":self.waves.counts(),"waveform_jobs":self.waves.submitted,"waveform_reuse":self.waves.reuse(),"summary":self.summary_bounds.get(),"span":self.camera.span,"inline_displays":self.state.as_ref().map_or(0,|s|self.displays.total(s)),"size":self.dimensions,"dpi_scale":self.factor,"displays":self.screens,
            "detached":self.float.is_some(),"video_ready":self.video.as_ref().is_some_and(|v|v.img.is_some()),
            "thumbnails":self.video.as_ref().map_or(0,|v| v.thumbnail_count())});
        info["review_panel"] = self
            .review_panel
            .as_ref()
            .zip(self.state.as_deref())
            .map_or(Value::Null, |(p, s)| p.status(s));
        info["cue_editor"] = self.cue_text.as_ref().map_or(Value::Null, |d| d.status());
        info["plugin_manager"] = self
            .manager
            .as_ref()
            .zip(self.state.as_ref())
            .map_or(Value::Null, |(m, s)| m.status(s, &self.views.current));
        info["hidden_plugins"] = json!(self.state.as_ref().map(|s| {
            s.music
                .effects
                .iter()
                .filter(|e| self.views.current.hidden(e.key))
                .map(|e| &e.uri)
                .collect::<Vec<_>>()
        }));
        if self.roll.enabled {
            info["piano"] = self.piano_info();
        }
        info["foldback"] = self
            .state
            .as_ref()
            .and_then(|s| self.foldback.status(s))
            .unwrap_or(Value::Null);
        info["inline_updates"] = self.displays.status();
        info["touched"] = self.recent_controls();
        info["pass_preview_points"] = json!(self.knobs.trails.count());
        info["dialog"] = json!(self.dialog_name());
        info["installer_busy"] = json!(self.installer.busy);
        info["windows"] = self.desk_status();
        info["keyboard"] = self.keys.status(self.state.as_deref());
        info["midi_log"] = self.midi_log.status();
        info["plugin_response"] = self.probe.status();
        info["plugin_load"] = self.loads.status();
        info["meterbridge"] = self.meterbridge.status();
        info["metering"] = self.meter_pref_status();
        let editors = self
            .native_ui
            .iter()
            .map(|e| e.status())
            .collect::<Vec<_>>();
        info["native_editor"] = editors.last().cloned().unwrap_or(Value::Null);
        info["native_editors"] = Value::Array(editors);
        info["plugins"] = Value::Array(
            self.other_panels
                .iter()
                .chain(self.inspector.iter())
                .map(|p| p.status())
                .collect(),
        );
        info["loudness_view"] = self.measurements.status(revision);
        info["spectral_view"] = self.fft.status(revision);
        info["rta"] = self.rta.status();
        info["region_line"] = self
            .region_line
            .as_ref()
            .map_or(Value::Null, |p| p.status());
        info["editor_views"] = self.views.presets.status();
        info["ui_frames"] = self.frames.status();
        info["plugin_host"] = self.host.status();
        info["plugin_picker"] = json!(self.plugin_picker_status());
        info["xrun_regions"] = json!(
            self.state
                .as_ref()
                .map_or(0, |s| s.region_index.marked().len())
        );
        info["selection"]["timeline"] = json!(self.edit.selection.timeline);
        info["busy"] = json!(self.waiting);
        info["notice"] = json!(self.status);
        info["session_properties"] = json!(self.settings.as_ref().map(|d| d.status()));
        info["ui_language"] = json!(crate::i18n::code());
        info["role_editor"] = if self.preferences == Some(6) {
            self.roles.status()
        } else {
            Value::Null
        };
        info["key_editor"] = if self.preferences == Some(3) {
            self.key_editor.status()
        } else {
            Value::Null
        };
        info["import_dialog"] = self
            .import_dialog
            .as_ref()
            .map(|d| d.status())
            .unwrap_or_default();
        info["session_dialog"] = self
            .session_dialog
            .as_ref()
            .map(|d| d.status())
            .unwrap_or_default();
        info["connections"] = self
            .connection_grid()
            .and_then(|grid| self.state.as_ref().map(|s| grid.status(s)))
            .unwrap_or(Value::Null);
        info["shuttle"] = self.shuttle_status();
        info["midi_take"] = json!(self.state.as_ref().and_then(|s| s.midi_take.as_deref()));
        info["fx_waves"] = self
            .fx_waves
            .status(self.state.as_deref(), self.views.current);
        info["midi_preview"] = self.midi_preview.status();
        info["capture_wave"] = self.trace.status();
        info["record_targets"] = json!(self.record_targets);
        info["remove_dialog"] = json!(self.removing.as_ref().map(|d| d.status()));
        info["duplicate_dialog"] = json!(self.duplicate.as_ref().map(|d| d.status()));
        info["capture_tracks"] = json!(self.state.as_ref().map(|s| &s.group_take));
        info["onsets"] = self.onset_status();
        info["properties"] = self.property_status();
        if let Some(s) = self.state.as_ref() {
            info["nudge_samples"] = json!(self.views.current.timing.nudge_samples(s.model.rate));
        }
        Ok(info)
    }
    pub(super) fn shortcut(
        &mut self,
        k: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let control = k.modifiers.control || k.modifiers.platform;
        let key = k.key.as_str();
        if self.gesture.is_none() && matches!(self.views.current.page, Page::Editor | Page::Split) {
            let action = match (control, k.modifiers.alt, k.modifiers.shift, key) {
                (true, false, true, "i" | "ш") => Some(self.select_lanes("invert")),
                (true, false, false, "t" | "е") => Some(self.select_lanes("all")),
                (false, true, redo, "z" | "я") => Some(self.selection_step(redo)),
                _ => None,
            };
            if let Some(result) = action {
                if let Err(message) = result {
                    self.status = message;
                }
                return true;
            }
        }
        if control && k.modifiers.shift && !k.modifiers.alt && matches!(key, "n" | "т") {
            self.add_channels(None);
            return true;
        }
        if control && key == "0" {
            let _ = self.workspace("workspace.reset", json!({}));
            return true;
        }
        if control && k.modifiers.alt && matches!(key, "z" | "я") {
            let _ = self.workspace("workspace.history", json!({"redo":k.modifiers.shift}));
            return true;
        }
        if matches!(self.views.current.page, Page::Editor | Page::Split)
            && self.gesture.is_none()
            && !k.modifiers.alt
            && let Some(n) = key
                .strip_prefix('f')
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| (1..=12).contains(n))
            && (control || (!k.modifiers.shift && self.has_editor_view(n)))
        {
            let action = if !control {
                "recall"
            } else if k.modifiers.shift {
                "clear"
            } else {
                "save"
            };
            self.editor_view_command(n, action);
            return true;
        }
        if self.views.current.page == Page::Mixer
            && self.gesture.is_none()
            && !k.modifiers.alt
            && !k.modifiers.shift
            && let Some(n) = key
                .strip_prefix('f')
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|n| (1..=8).contains(n))
            && (control || self.stored_mix(n))
        {
            let at = self.pointer.unwrap_or_else(|| point(px(12.), px(320.)));
            if control {
                self.mix_name(n, false, at);
            } else {
                self.recall_mix(n, false);
            }
            return true;
        }
        if matches!(key, "e" | "у")
            && !self.views.current.lab_keys
            && (control != k.modifiers.alt)
            && !(control && k.modifiers.shift)
        {
            self.open_export(if control {
                0
            } else if k.modifiers.shift {
                2
            } else {
                1
            });
            return true;
        }
        if k.modifiers.alt && !control && !k.modifiers.shift && matches!(key, "m" | "ь" | "e" | "у")
        {
            self.show(if matches!(key, "m" | "ь") {
                Page::Mixer
            } else {
                Page::Editor
            });
            return true;
        }
        if key.starts_with('f')
            && key.len() > 1
            && (control || k.modifiers.alt || k.modifiers.shift)
        {
            return false;
        }
        match key {
            "escape" => {
                self.menu = None;
                self.menu_sample = None;
                self.cancel_drag();
            }
            "f3" => self.show(Page::Editor),
            "f4" if !k.modifiers.alt => self.show(Page::Mixer),
            "f5" => self.show(Page::Split),
            "f6" => self.toggle_devices(),
            "f7" => self.toggle_video(),
            "f8" => self.show(Page::Piano),
            "f9" => self.show(Page::Recorder),
            "f10" => self.show(Page::Cues),
            "f11" => self.float_video(w, cx),
            "f" | "а" if !control && !k.modifiers.alt => self.change(|p| {
                if k.modifiers.shift {
                    p.reduced = !p.reduced
                } else {
                    p.follow = p.follow.next()
                }
            }),
            "z" | "я"
                if !control
                    && !k.modifiers.alt
                    && matches!(self.views.current.page, Page::Editor | Page::Split) =>
            {
                if k.modifiers.shift && !self.views.current.lab_keys {
                    self.go_view("toggle");
                } else if !self.views.current.lab_keys
                    && self
                        .state
                        .as_ref()
                        .and_then(|s| self.edit_extent(s))
                        .is_some()
                {
                    self.go_view("selection");
                } else if let Some(s) = &self.state {
                    let width = (self.dimensions.0 - SIDE - 120.).max(60.) as u64;
                    let samples = (width / 8).max(1);
                    let zoom = (s.snap.session.end.max(1) as u64)
                        .div_ceil(samples)
                        .min(1 << 30)
                        .next_power_of_two() as u32;
                    self.change(|p| {
                        p.zoom_quarters = 0;
                        p.zoom = if p.zoom == zoom { 1 } else { zoom }
                    });
                }
            }
            "left" | "right"
                if control
                    && !k.modifiers.alt
                    && matches!(self.views.current.page, Page::Editor | Page::Split) =>
            {
                if let Some(s) = &self.state {
                    if !k.modifiers.shift && !self.views.current.lab_keys {
                        let (tracks, regions) = self
                            .region_address()
                            .unwrap_or_else(|| (self.audio_lanes(), Vec::new()));
                        if tracks.is_empty() {
                            self.status = crate::tr("Выберите аудиообласть или дорожку").into();
                        } else {
                            self.send(Action::Transient(json!({"tracks":tracks,"regions":regions,"forward":key=="right","frame":s.snap.session.transport.sample})));
                        }
                        return true;
                    }
                    let delta = if key == "left" { -1 } else { 1 };
                    let frame = (s.snap.session.transport.sample + delta)
                        .clamp(0, s.snap.session.end.max(0));
                    self.send(Action::Seek(frame));
                }
            }
            "pageup" | "pagedown" if !k.modifiers.alt => {
                let lateral = k.modifiers.shift || self.views.current.lab_keys;
                self.go_view(match (lateral, key == "pageup") {
                    (true, true) => "back",
                    (true, false) => "forward",
                    (false, true) => "up",
                    _ => "down",
                });
            }
            _ => return false,
        }
        true
    }
    pub(super) fn divider(&self, cx: &Context<Self>, edge: Edge) -> Div {
        let line = div()
            .flex_none()
            .bg(rgb(if self.cinema() {
                self.colors().dark
            } else {
                0x191919
            }))
            .hover(|b| {
                b.bg(rgb(if self.cinema() {
                    self.colors().accent
                } else {
                    GREEN
                }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    if edge == Edge::Summary && e.click_count == 2 {
                        v.change(|p| p.summary_height = overview::default_height());
                    } else {
                        v.gesture =
                            Some(Gesture::Size(edge, e.position, Box::new(v.views.current)));
                    }
                    cx.notify();
                }),
            );
        if edge == Edge::Summary {
            line.h(px(3.)).w_full().cursor_row_resize()
        } else if matches!(edge, Edge::Split | Edge::Tray) {
            line.h(px(5.)).w_full().cursor_row_resize()
        } else {
            line.w(px(if matches!(edge, Edge::List) { 3. } else { 5. }))
                .h_full()
                .cursor_col_resize()
        }
    }
    pub(super) fn cancel_drag(&mut self) {
        self.cancel_level();
        match self.gesture.take() {
            Some(Gesture::Level(d)) => d.ride(self, false),
            Some(Gesture::Knob(d)) => d.ride(self, false),
            Some(Gesture::Inspector(d)) => d.release(self),
            Some(Gesture::Selection(d)) => {
                self.edit = d.previous;
                self.selected = d.previous_route;
                self.camera.scroll(d.original);
                self.scroll.scroll_to(d.original_row);
            }
            Some(Gesture::VerticalSummary(d)) => d.cancel(self),
            Some(Gesture::ResizeSummary(d)) => d.cancel(self),
            Some(Gesture::Overview { original, .. }) => self.camera.scroll(original),
            Some(Gesture::MidiClip(d)) => d.cancel(self),
            Some(Gesture::Clip(d)) => d.cancel(self),
            Some(Gesture::Scrub(d)) => self.camera.scroll(d.original),
            Some(Gesture::Size(_, _, p)) => self.views.current = *p,
            Some(
                Gesture::AutomationHeight(_, _, _, _, tracks) | Gesture::Lane(_, _, _, _, tracks),
            ) => {
                self.views.tracks = tracks;
                self.scroll.remeasure();
            }
            _ => (),
        }
    }
    pub(super) fn drag(&mut self, at: Point<Pixels>, finish: bool) {
        let Some(mut g) = self.gesture.take() else {
            return;
        };
        match &mut g {
            Gesture::MixScene => {
                if finish {
                    self.cancel_level();
                }
            }
            Gesture::Room(k) => k.drag(self, at, finish),
            Gesture::Knob(m) => m.drag(self, at, finish),
            Gesture::Parameter(m) => m.drag(self, at, finish),
            Gesture::RegionParameter(d) => d.drag(self, at, finish),
            Gesture::CurveSpan(m) => m.drag(self, at, finish),
            Gesture::Inspector(m) => m.drag(self, at, finish),
            Gesture::Scrub(d) => {
                d.x = at.x;
                d.scale.start = self.camera.start;
                let frame = self.snap_pointer(d.scale, d.x, d.bypass);
                if finish {
                    self.send(Action::Seek(frame));
                }
            }
            Gesture::VerticalSummary(d) => d.drag(self, at.y),
            Gesture::ResizeSummary(d) => d.drag(self, at.x, finish),
            Gesture::Overview {
                scale,
                grab,
                x,
                seek,
                ..
            } => {
                *x = at.x;
                let t = scale.time(*x);
                if !*seek {
                    self.camera
                        .scroll((t - *grab).min((scale.span - self.camera.span()).max(0)));
                } else if finish {
                    self.send(Action::Seek(
                        t.clamp(0, self.state.as_ref().map_or(0, |s| s.snap.session.end)),
                    ));
                }
            }
            Gesture::Selection(d) => self.drag_selection(d, at, finish),
            Gesture::Note(d) => d.drag(self, at, finish),
            Gesture::MidiClip(d) => d.drag(self, at, finish),
            Gesture::Clip(d) => self.clip_drag(d, at, finish),
            Gesture::Flag(d) => self.flag_drag(d, at, finish),
            Gesture::Size(edge, origin, p) => {
                self.views.current =
                    edge.resize(**p, (at.x - origin.x).into(), (at.y - origin.y).into());
                if finish {
                    self.views.commit(**p);
                    self.save_view();
                }
            }
            Gesture::AutomationHeight(route, key, y, base, prev) => {
                let h = (f32::from(*base) + f32::from(at.y) - *y)
                    .round()
                    .clamp(fx_lane::H, 768.) as u16;
                self.views
                    .tracks
                    .0
                    .entry(route.clone())
                    .or_default()
                    .set_fx_height(key.clone(), h);
                self.scroll.remeasure();
                if finish && *prev != self.views.tracks {
                    self.views
                        .remember(self.views.current, std::mem::take(prev));
                    self.save_tracks();
                }
            }
            Gesture::Lane(route, y, base, i, prev) => {
                let height = (*base as f32 + f32::from(at.y) - *y)
                    .round()
                    .clamp(26., 768.) as u16;
                if height == *base {
                    self.views.tracks = prev.clone();
                } else {
                    self.views.tracks.0.entry(route.clone()).or_default().height = height;
                }
                if *i < self.scroll.item_count() {
                    self.scroll.remeasure_items(*i..*i + 1);
                }
                if finish && *prev != self.views.tracks {
                    self.views
                        .remember(self.views.current, std::mem::take(prev));
                    self.save_tracks();
                }
            }
            Gesture::Level(slide) => slide.drag(self, at, finish),
            Gesture::Move(route, slot, x) => {
                let d = f32::from(at.x) - *x;
                if finish && d.abs() > 48. {
                    self.send(Action::Console(
                        json!({"op":"console.move","route":route,"slot":slot,"before":d<0.}),
                    ));
                }
            }
        }
        if !finish {
            self.gesture = Some(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, Edge, Follow, Instant, Layout, Page, Views};
    #[test]
    fn invalid_profile_is_distinct_from_first_launch() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("live-v1.json");
        assert_eq!(Layout::read_path(&file).unwrap(), None);
        std::fs::write(&file, b"{").unwrap();
        assert!(Layout::read_path(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{");
        std::fs::write(&file, serde_json::to_vec(&Layout::default()).unwrap()).unwrap();
        assert_eq!(Layout::read_path(&file).unwrap(), Some(Layout::default()));
        let mut old = serde_json::to_value(Layout::default()).unwrap();
        old.as_object_mut().unwrap().remove("metering");
        let mut padded = serde_json::to_vec_pretty(&old).unwrap();
        padded.resize(8192, b' ');
        std::fs::write(&file, &padded).unwrap();
        assert_eq!(Layout::read_path(&file).unwrap(), Some(Layout::default()));
        padded.resize(65537, b' ');
        std::fs::write(&file, &padded).unwrap();
        assert!(Layout::read_path(&file).is_err());
    }
    #[test]
    fn summary_fits_without_changing_the_preference() {
        let mut p = Layout::default();
        let mut legacy = serde_json::to_value(p).unwrap();
        legacy.as_object_mut().unwrap().remove("summary_height");
        assert_eq!(
            Layout::decode(&serde_json::to_vec(&legacy).unwrap()),
            Some(p)
        );
        p = Edge::Summary.resize(p, 0., -380.);
        assert_eq!(p.summary_height, 240);
        assert!(p.fitted(960., 510.).summary_height < 240);
        p.page = Page::Split;
        p.devices = true;
        let small = p.fitted(1280., 720.);
        assert!(small.devices && small.summary_height == 40);
        assert_eq!(p.fitted(1920., 1080.).summary_height, 240);
        assert_eq!(Edge::Summary.resize(p, 0., 380.).summary_height, 21);
        p.summary_height = 241;
        assert!(Layout::decode(&serde_json::to_vec(&p).unwrap()).is_none());
    }
    #[test]
    fn default_geometry_and_safe_restore() {
        let a = Layout::default();
        assert_eq!((a.width, a.list), (110, 288));
        assert_eq!(Layout::decode(&serde_json::to_vec(&a).unwrap()), Some(a));
        for z in [0, 3, 1 << 31] {
            assert!(
                Layout::decode(&serde_json::to_vec(&Layout { zoom: z, ..a }).unwrap()).is_none()
            );
        }
        assert!(Layout::decode(b"{}").is_none());
        let compact = Layout {
            page: Page::Split,
            devices: true,
            ..a
        }
        .fitted(1260., 776.);
        assert!(compact.devices && compact.tray + compact.dock + 10 + 200 <= 776 - 196);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let b = Layout {
                page: Page::Split,
                video: true,
                regions: true,
                devices: true,
                ..a
            }
            .fitted(1920. / scale, 1080. / scale);
            assert!(b.dock as f32 + 280. <= 1080. / scale);
            assert!(b.side as f32 + 590. <= 1920. / scale);
        }
    }
    #[test]
    fn per_track_overrides_persist_and_follow_layout_history() {
        let mut v = Views::default();
        let prev = v.tracks.clone();
        let l = v.tracks.0.entry("213".into()).or_default();
        l.narrow = true;
        l.height = 296;
        l.visible = false;
        v.remember(v.current, prev);
        let old = v.current;
        assert!(old.log_wave);
        v.current.log_wave = false;
        v.current.zoom = 1 << 22;
        v.commit(old);
        assert!(v.step(false) && v.current.log_wave);
        assert_eq!(v.tracks.height("213"), Some(296));
        assert!(v.step(false) && !v.tracks.hidden("213"));
        assert!(v.step(true) && v.step(true));
        assert!(!v.current.log_wave);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Studio.gpui-tracks.json");
        v.tracks.save(&path).unwrap();
        let loaded = super::Tracks::read(&path).unwrap().unwrap();
        assert!(loaded == v.tracks && loaded.narrow("213"));
        v.tracks.0.get_mut("213").unwrap().height = 26;
        v.tracks.save(&path).unwrap();
        assert_eq!(
            super::Tracks::read(&path).unwrap().unwrap().height("213"),
            Some(26)
        );
        v.tracks.0.get_mut("213").unwrap().height = 25;
        assert!(v.tracks.save(&path).is_err());
        assert_eq!(
            super::Tracks::read(&path).unwrap().unwrap().height("213"),
            Some(26)
        );
        std::fs::write(&path, serde_json::to_vec(&v.tracks).unwrap()).unwrap();
        assert!(super::Tracks::read(&path).is_err());
    }
    #[test]
    fn layout_history_keeps_large_dimensions() {
        let mut views = Views::default();
        let start = views.current;
        views.current = Edge::Side.resize(start, -104., 0.);
        views.commit(start);
        assert!(views.current.fitted(1024., 700.).side < views.current.side);
        assert!(views.step(false));
        assert_eq!(views.current, start);
        assert!(views.step(true));
        assert_eq!(views.current.side, 446);
        let lists = Layout {
            regions: true,
            ..views.current
        };
        assert_eq!(lists.fitted(1920., 1036.).side, 272);
        let wide = Edge::Side.resize(lists, -104., 0.);
        assert_eq!(wide.fitted(1920., 1036.).side, 376);
        assert_eq!(wide.side, 446);
    }
    #[test]
    fn last_seek_wins_and_reduced_is_immediate() {
        let mut c = Camera::default();
        let mut p = Layout {
            zoom: 4,
            follow: Follow::Smooth,
            ..Layout::default()
        };
        let t = Instant::now();
        c.update(p, 0, 4000, false, t);
        assert!(c.update(p, 3000, 4000, false, t).2);
        let (x, _, _) = c.update(
            p,
            3000,
            4000,
            false,
            t + std::time::Duration::from_millis(100),
        );
        assert!((1..2400).contains(&x));
        c.update(
            p,
            1700,
            4000,
            false,
            t + std::time::Duration::from_millis(120),
        );
        assert_eq!(
            c.update(p, 1700, 4000, false, t + std::time::Duration::from_secs(1))
                .0,
            1200
        );
        p.reduced = true;
        assert_eq!(c.update(p, 3900, 4000, false, t), (3000, 1000, false));
        c.scroll(250);
        assert_eq!(c.update(p, 3900, 4000, false, t).0, 250);
        p.follow = Follow::Fixed;
        assert_eq!(c.update(p, 1300, 4000, true, t).0, 800);
    }
}
